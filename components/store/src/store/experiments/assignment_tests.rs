//! Which experiments a new session joins, over random input. The answers in
//! `assignment_answers.txt` were recorded before the decision left the SQL.
use std::fmt::Write as _;

use serde_json::{Value, json};

use super::tests::{create_owner, sample_session};
use super::*;
use crate::model::SessionMeta;
use crate::store::Store;

const CASES: u32 = 400;
const LAYERS: [&str; 3] = ["cowboy_mcp", "matrix_mcp", "prompt"];

/// The same numbers on every machine.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % limit
    }

    fn percent(&mut self, share: usize) -> bool {
        self.below(100) < share
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

fn overrides(layer: &str, variant: usize) -> Value {
    let all = match layer {
        "cowboy_mcp" => json!([
            {"cowboy_mcp": {"profile": "v1_current"}},
            {"cowboy_mcp": {"profile": "v2_compact"}},
            {"cowboy_mcp": {"profile": "v2_compact", "min_shim_version": "0.9.0"}},
        ]),
        "matrix_mcp" => json!([
            {"matrix_mcp": {"surface_id": "legacy_hybrid"}},
            {"matrix_mcp": {"surface_id": "direct_v1"}},
            {"matrix_mcp": {"surface_id": "blitz_lean", "attested_instance_id": "zion-1"}},
        ]),
        _ => json!([
            {"prompt": {"call_profile_id": "default", "guidance_digest": "d"}},
            {"prompt": {"call_profile_id": "short", "guidance_digest": "d"}},
            {"prompt": {"call_profile_id": "long", "guidance_digest": "d"}},
        ]),
    };
    all[variant].clone()
}

fn spec(numbers: &mut Numbers, id: &str, layer: &str) -> Value {
    let maybe = |numbers: &mut Numbers, values: Value| {
        if numbers.percent(9) {
            values
        } else {
            json!([])
        }
    };
    let machine = numbers.pick(&["hawk", "ovh"]);
    let first = 1000 * u32::try_from(numbers.below(11)).unwrap();
    json!({
        "id": id, "name": id, "layer": layer, "seed": format!("seed-{}", numbers.below(3)),
        "targeting": {
            "providers": maybe(numbers, json!(["codex", "claude-code"])),
            "models": maybe(numbers, json!(["large"])),
            "machines": maybe(numbers, json!([machine])),
            "workspace_ids": maybe(numbers, json!(["cowboy"])),
            "folder_ids": maybe(numbers, json!(["folder"])),
            "origins": maybe(numbers, json!(["web"])),
            "fork_policy": numbers.pick(&["baseline_unassigned", "inherit_non_randomized"]),
            "continuation_policy": numbers.pick(&["baseline_unassigned", "fresh_enroll"]),
        },
        "preregistration": {"primary_metric": "m"},
        "arms": [
            {"id": "a", "role": "control", "weight_bps": first,
             "overrides": overrides(layer, 0)},
            {"id": "b", "role": "treatment", "weight_bps": 10_000 - first,
             "overrides": overrides(layer, 1 + numbers.below(2))},
        ],
    })
}

async fn insert_experiment(numbers: &mut Numbers, store: &Store, owner: &str, id: &str, at: usize) {
    let layer = LAYERS[at];
    let spec = spec(numbers, id, layer);
    let state = if numbers.percent(80) {
        "running"
    } else {
        numbers.pick(&["draft", "paused", "halted_safety", "concluded"])
    };
    let (fenced, revision) = (u8::from(numbers.percent(12)), 1 + numbers.below(4));
    store
        .execute_for_test(&format!(
            "INSERT INTO experiments (id, owner_user_id, name, description, layer, state, \
              revision, spec_sha256, spec_json, safety_fenced, created_at_ms, updated_at_ms) \
             VALUES ('{id}', '{owner}', '{id}', '', '{layer}', '{state}', {revision}, \
              '{}', '{spec}', {fenced}, 1, 1)",
            "0".repeat(64),
        ))
        .await
        .unwrap();
}

fn session(numbers: &mut Numbers, case: u32, owner: &str) -> SessionMeta {
    let mut meta = sample_session(
        &format!("sess-{case}"),
        owner,
        numbers.pick(&["codex", "claude-code", "grok"]),
    );
    meta.created_at_ms = Some(1_700_000_000_000 + i64::from(case) * 977);
    if numbers.percent(20) {
        meta.workspace_id = None;
    }
    if numbers.percent(20) {
        meta.origin = crate::model::SessionOrigin::Api;
    }
    meta.system = numbers.percent(5);
    if numbers.percent(5) {
        meta.owner_user_id = None;
    }
    if numbers.percent(25) {
        meta.forked_from = Some(format!("parent-{case}"));
    } else if numbers.percent(20) {
        meta.continued_from = Some(format!("parent-{case}"));
    }
    meta
}

fn parent_assignment(
    numbers: &mut Numbers,
    id: &str,
    at: usize,
) -> SessionExperimentAssignmentRecord {
    SessionExperimentAssignmentRecord {
        agent_no: 1,
        session_id: "sess-parent".into(),
        session_created_at_ms: 5,
        experiment_id: id.into(),
        experiment_revision: 1,
        layer: ExperimentLayer::parse(LAYERS[at]).unwrap(),
        arm_id: [Some("a"), Some("b"), Some("gone"), None][numbers.below(4)].map(Into::into),
        assignment_prob_bps: None,
        assignment_source: AssignmentSource::Randomized,
        exposure_state: ExposureState::Exposed,
        ineligible_reason: None,
        resolved_target_json: "{}".into(),
        assigned_at_ms: 5,
    }
}

fn enrollment(numbers: &mut Numbers, experiments: &[(String, usize)]) -> SessionEnrollmentInput {
    let mut input = SessionEnrollmentInput {
        enabled: numbers.percent(90),
        model: numbers.percent(60).then(|| "large".into()),
        folder_id: numbers.percent(50).then(|| "folder".into()),
        ..Default::default()
    };
    for key in [
        "cowboy_mcp:v1_current",
        "cowboy_mcp:v2_compact",
        "matrix_mcp:legacy_hybrid",
        "matrix_mcp:direct_v1",
        "matrix_mcp:zion-1:blitz_lean",
        "prompt:default",
        "prompt:short",
        "prompt:long",
    ] {
        let mut readiness = EndpointReadiness::ready();
        match numbers.below(30) {
            0 => continue,
            1 => readiness = EndpointReadiness::unavailable("asleep"),
            2 => readiness.ready = false,
            3 => readiness.serving_version_digest = Some("served".into()),
            _ => {}
        }
        input.endpoint_readiness.insert(key.into(), readiness);
    }
    if numbers.percent(15) {
        input.runtime_supports_experiment_extensions = Some(false);
    }
    if numbers.percent(10) {
        input.cowboy_mcp_shim_verified = Some(false);
    }
    if numbers.percent(70) {
        input.serving_shim_version = Some(numbers.pick(&["1.0.0", "0.2.0"]).into());
    }
    for (id, at) in experiments {
        if numbers.percent(75) {
            input
                .parent_assignments
                .push(parent_assignment(numbers, id, *at));
        }
    }
    if numbers.percent(15) {
        let id = match experiments.first() {
            Some((id, _)) if numbers.percent(85) => id.clone(),
            _ => "missing".into(),
        };
        input.debug_pin = Some(DebugPinRequest {
            experiment_id: id,
            arm_id: numbers.pick(&["a", "b", "b", "gone"]).into(),
        });
    }
    input
}

fn line(record: &SessionExperimentAssignmentRecord) -> String {
    let target: Value = serde_json::from_str(&record.resolved_target_json).unwrap();
    format!(
        "{} r{} {} arm={} p={} {}/{} {} {}",
        record.experiment_id,
        record.experiment_revision,
        record.layer.as_str(),
        record.arm_id.as_deref().unwrap_or("-"),
        record.assignment_prob_bps.unwrap_or(-1),
        record.assignment_source.as_str(),
        record.exposure_state.as_str(),
        record.ineligible_reason.as_deref().unwrap_or("-"),
        &sha256_hex(&target.to_string())[..8],
    )
}

async fn answers(store: &Store) -> String {
    let mut numbers = Numbers(20_261_223);
    let mut out = String::new();
    for case in 0..CASES {
        let owner = format!("{case:032x}");
        create_owner(store, &owner, &format!("user-{case}")).await;
        // Before any experiment, so that it joins none.
        let parent = sample_session(&format!("parent-{case}"), &owner, "codex");
        let none = store.insert_session_with_enrollment(&parent, None).await;
        assert!(none.unwrap().is_empty());
        let mut experiments = Vec::new();
        for at in 0..LAYERS.len() {
            if numbers.percent(75) {
                let id = format!("exp-{case}-{at}");
                insert_experiment(&mut numbers, store, &owner, &id, at).await;
                experiments.push((id, at));
            }
        }
        let meta = session(&mut numbers, case, &owner);
        let input = numbers
            .percent(92)
            .then(|| enrollment(&mut numbers, &experiments));
        let answer = store
            .insert_session_with_enrollment(&meta, input.as_ref())
            .await;
        let saved = store
            .list_session_experiment_assignments(&meta.id)
            .await
            .unwrap();
        match answer {
            Ok(records) => {
                let mut told: Vec<_> = records.iter().map(line).collect();
                let mut kept: Vec<_> = saved.iter().map(line).collect();
                let joined = if told.is_empty() {
                    "none".into()
                } else {
                    told.join("; ")
                };
                writeln!(out, "{case}: {joined}").unwrap();
                told.sort();
                kept.sort();
                assert_eq!(told, kept, "case {case}");
                for record in &records {
                    assert_eq!(record.session_id, meta.id);
                    assert_eq!(Some(record.session_created_at_ms), meta.created_at_ms);
                }
            }
            Err(error) => {
                writeln!(out, "{case}: refused {error:#}").unwrap();
                assert!(saved.is_empty());
                let kept = store
                    .p10_session_exists_for_owner(&meta.id, &owner)
                    .await
                    .unwrap();
                assert!(!kept, "case {case} left a session without its assignment");
            }
        }
    }
    out
}

async fn check(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let answers = answers(&store).await;
    let recorded = include_str!("assignment_answers.txt");
    for word in [
        "randomized",
        "fork_inherited",
        "debug_pin",
        "ineligible",
        "refused",
    ] {
        assert!(answers.contains(word), "no case with {word}:\n{answers}");
    }
    assert!(answers == recorded, "the answers changed:\n{answers}");
}

#[tokio::test]
async fn sqlite_assignments_are_as_recorded() {
    check("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_assignments_are_as_recorded() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    check(&url).await;
}
