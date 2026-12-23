//! Where Automations and default projects are placed, recorded before the
//! decision was taken out of the resolution, together with how many statements
//! each answer costs. A changed digest is a changed answer or another number of
//! reads.
use super::super::folder_defaults;
use super::resolve_authoritative_placement;
use crate::automations::spec::AutomationSpecV1;
use crate::core::Hub;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::store::provider_accounts::{Change, Mutation, MutationResult};
use crate::store::{MachineRecord, STATEMENTS};
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// The answers, and the answers with their reads.
const ANSWERS: &str = "6359c8fa920ca0f7a54dc566c7d22de52b86ada961335c8e8471c3ea819d91d9";
const WITH_READS: &str = "0e533b6a36cb171a7846189a82826efca36f7653ccc6d8cda8b8df84f6bde42c";
pub(in super::super) const MACHINES: [&str; 4] = ["falcon", "hawk", "local", "sparrow"];

pub(in super::super) struct Rng(pub(in super::super) u64);

impl Rng {
    pub(in super::super) fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % bound
    }

    pub(in super::super) fn of<T: Copy>(&mut self, items: &[T]) -> T {
        items[usize::try_from(self.below(items.len() as u64)).unwrap()]
    }

    pub(super) fn requested(&mut self) -> Option<&'static str> {
        self.of(&[None, None, None, Some(" "), Some("hawk"), Some(" falcon ")])
    }
}

fn inventory(rng: &mut Rng) -> Value {
    let projects = [
        json!({"id": "p1", "display_name": "columbus", "canonical_path": "/work/columbus"}),
        json!({"id": "p2", "display_name": "matrix", "canonical_path": "/work/matrix"}),
        json!({"id": "p3", "display_name": "matrix", "canonical_path": "/work/other"}),
        json!({"id": "p4", "display_name": "broken", "canonical_path": " "}),
    ];
    let workspaces: Vec<_> = projects.into_iter().filter(|_| rng.below(3) > 0).collect();
    let plugins: Vec<_> = ["codex", "claude-code", "antigravity"]
        .into_iter()
        .filter_map(|id| {
            let key = rng.of(&["id", "provider_id"]);
            (rng.below(2) > 0).then(|| json!({ key: id }))
        })
        .collect();
    let mut inventory = json!({});
    if rng.below(12) > 0 {
        inventory["workspaces"] = workspaces.into();
    }
    if rng.below(8) > 0 {
        inventory["plugins"] = plugins.into();
    }
    if rng.below(40) == 0 {
        inventory["workspaces"] = "unreadable".into();
    }
    inventory
}

fn machine(rng: &mut Rng, id: &str) -> MachineRecord {
    MachineRecord {
        id: id.into(),
        display_name: id.into(),
        connection_mode: "outbound_wss".into(),
        platform: "linux".into(),
        architecture: "x86_64".into(),
        status: "online".into(),
        inventory: inventory(rng),
        last_seen_at_ms: None,
        revoked: rng.below(6) == 0,
        fingerprint: None,
    }
}

/// Each Machine is missing once in `of` times.
pub(in super::super) fn some_machines(rng: &mut Rng, of: u64) -> Vec<MachineRecord> {
    let mut machines = Vec::new();
    for id in MACHINES {
        if rng.below(of) > 0 {
            machines.push(machine(rng, id));
        }
    }
    machines
}

pub(super) fn spec(rng: &mut Rng) -> AutomationSpecV1 {
    let machine = rng.of(&[
        "falcon", "hawk", " hawk ", "local", "sparrow", "ovh", "nowhere",
    ]);
    let providers = [
        "auto",
        "auto",
        "codex",
        "codex",
        "claude-code",
        "claude-code",
        "antigravity",
        "other",
    ];
    let mode = rng.of(&[
        "context_only",
        "read_only_snapshot",
        "isolated_worktree",
        "project_checkout",
    ]);
    let project = rng.of(&["p1", "p2", "matrix", "columbus", "p4", " ", "missing"]);
    let mut spec = json!({
        "schema": "fixture", "slug": "fixture", "title": "Fixture",
        "trigger": {"kind": "manual"},
        "target": {"machine": machine, "workspace": {"mode": mode}},
        "agent": {
            "provider": rng.of(&providers),
            "execution_profile": rng.of(&["read_only_offline", "trusted_unattended"]),
            "read_confinement": "strict_inputs",
        },
        "prompt": {},
    });
    if rng.below(8) > 0 {
        spec["target"]["workspace"]["project"] = project.into();
    }
    if rng.below(4) == 0 {
        spec["preflight"] =
            json!({"enabled": rng.below(2) > 0, "runtime": "deno", "script": "check.ts"});
    }
    serde_json::from_value(spec).unwrap()
}

/// Made up; nothing signs or seals with it.
fn key(machine: &str, role: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(format!("{machine} {role}")))
}

async fn record(url: &str) {
    let bridge = Arc::new(crate::server::peer_notices::tests::UnusedAgentApi);
    let fixture = Fixture::with_hub_url(bridge, Hub::new(), "placement", Some(url), None).await;
    let state = &fixture.state;
    let store = state.store.clone().unwrap();
    let mut accounts = Vec::new();
    for (index, provider) in ["codex", "claude-code"].into_iter().enumerate() {
        let create = Mutation {
            expected_revision: store.provider_accounts(OWNER_ID).await.unwrap().revision,
            change: Change::Create {
                provider_id: provider.into(),
                label: provider.into(),
            },
        };
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(OWNER_ID, &format!("account-{index}"), &create)
            .await
            .unwrap()
        else {
            panic!("the account was not created");
        };
        accounts.push(created.account_id);
    }
    let disable = Mutation {
        expected_revision: store.provider_accounts(OWNER_ID).await.unwrap().revision,
        change: Change::SetEnabled {
            id: accounts[1].clone(),
            enabled: false,
        },
    };
    store
        .mutate_provider_accounts(OWNER_ID, "disable", &disable)
        .await
        .unwrap();
    for machine in ["falcon", "hawk", "sparrow"] {
        let token = store
            .create_machine_enrollment(machine, machine, 60)
            .await
            .unwrap();
        let sign = format!("ssh-ed25519 {}", key(machine, "sign"));
        store
            .consume_machine_enrollment(&token, &sign, &key(machine, "seal"))
            .await
            .unwrap();
    }
    let mut rng = Rng(41);
    let (mut answers, mut with_reads) = (Sha256::new(), Sha256::new());
    let mut seen = std::collections::BTreeMap::<String, u32>::new();
    for step in 0..3_000 {
        if step == 2_000 {
            store.revoke_machine("sparrow").await.unwrap();
        }
        let machine = rng.of(&["falcon", "hawk", "sparrow"]);
        let sign = format!("ssh-ed25519 {}", key(machine, "sign"));
        let inventory = inventory(&mut rng);
        // A revoked Machine cannot report.
        let _ = store
            .machine_connected(
                machine,
                &sign,
                "epoch",
                "linux",
                "x86_64",
                "outbound_wss",
                &inventory,
            )
            .await;
        let mut spec = spec(&mut rng);
        spec.agent.account = match rng.below(6) {
            0 => Some(accounts[0].as_str().to_owned()),
            1 => Some(accounts[1].as_str().to_owned()),
            2 => Some(" ".into()),
            _ => None,
        };
        let requested = rng.requested();
        let before = STATEMENTS.load(Ordering::Relaxed);
        let placed = resolve_authoritative_placement(state, OWNER_ID, &spec, requested).await;
        let statements = STATEMENTS.load(Ordering::Relaxed) - before;
        let code = placed.as_ref().map_or_else(|(code, _)| *code, |_| "placed");
        *seen.entry(code.to_owned()).or_default() += 1;
        let mut answer = format!("{placed:?}\n");
        // Account IDs are drawn at random.
        for (index, account) in accounts.iter().enumerate() {
            answer = answer.replace(account.as_str(), &format!("account-{index}"));
        }
        answers.update(&answer);
        with_reads.update(format!("{answer}after {statements}\n"));

        let machine = rng.of(&[None, None, Some("hawk"), Some("sparrow"), Some("nowhere")]);
        let project = rng.of(&[
            None,
            Some("p2"),
            Some("matrix"),
            Some("columbus"),
            Some("no"),
        ]);
        let before = STATEMENTS.load(Ordering::Relaxed);
        let chosen = folder_defaults::default_workspace(state, machine, project).await;
        let statements = STATEMENTS.load(Ordering::Relaxed) - before;
        answers.update(format!("{chosen:?}\n"));
        with_reads.update(format!("{chosen:?} after {statements}\n"));
    }
    eprintln!("{seen:?}");
    for expected in [
        "placed",
        "machine_not_enrolled",
        "split_runtime_unavailable_in_phase_1a",
        "colocated_trusted_unattended_refused",
        "workspace_not_enrolled",
        "provider_not_installed",
        "pinned_provider_account_unavailable",
        "machine_fingerprint_missing",
    ] {
        assert!(seen.contains_key(expected), "{expected} in {seen:?}");
    }
    let digests = [answers, with_reads].map(|digest| format!("{:x}", digest.finalize()));
    assert_eq!(digests, [ANSWERS, WITH_READS]);
}

#[tokio::test]
async fn an_automation_is_placed_with_the_recorded_reads() {
    // One connection: each new one to a file asks for its settings, which counts.
    record("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "requires the owned isolated PostgreSQL fixture"]
async fn postgres_an_automation_is_placed_with_the_recorded_reads() {
    let url = std::env::var("MATRIX_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    record(&url).await;
}
