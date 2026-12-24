//! The definitions in both places, and every point at which a move can end.
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{
    assignment_tests::{Numbers, enrollment, overrides},
    ledger::ExperimentTables,
    tests::{create_owner, sample_session},
    *,
};
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    ledger_format,
    store::{Store, preferences::faults::failing_at},
};

const OWNER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HUMAN: ExperimentActorKind = ExperimentActorKind::HumanUi;
const PRINCIPAL: &str = r#"{"kind":"human"}"#;
/// The first two want the same layer.
const IDS: [&str; 4] = ["exp-one", "exp-two", "exp-three", "exp-four"];
const LAYERS: [&str; 4] = ["matrix_mcp", "matrix_mcp", "prompt", "cache_policy"];

struct Host {
    dir: tempfile::TempDir,
    url: String,
    store: Store,
}

fn floor(dir: &Path, reader: u32) -> PathBuf {
    let path = dir.join("floor");
    let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
    std::fs::write(&path, text).unwrap();
    path
}

impl Host {
    async fn new(url: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        floor(dir.path(), ledger_format::EXPERIMENTS);
        let file = format!("sqlite://{}/main.sqlite?mode=rwc", dir.path().display());
        let url = url.unwrap_or(&file).to_owned();
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        create_owner(&store, OWNER, "owner").await;
        create_owner(&store, OTHER, "other").await;
        Self { dir, url, store }
    }

    /// Another process with the same main Store.
    async fn restart(&mut self) {
        self.store = Store::connect(&self.url, self.dir.path().join("artifacts"))
            .await
            .unwrap();
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn ledger(&self) -> Ledger {
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let home = self.home();
        Ledger::start(HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap())
    }

    async fn move_there(&self, ledger: &Ledger) -> anyhow::Result<()> {
        let floor = self.dir.path().join("floor");
        self.store
            .move_experiments_for_test(&self.home(), ledger, &floor)
            .await
    }

    async fn locate(&self) {
        let home = Some(self.home());
        self.store.locate_experiments(home).await.unwrap();
    }

    async fn mark(&self) -> Option<String> {
        self.store.moved_mark::<ExperimentTables>().await.unwrap()
    }

    async fn insert(&self, id: &str) -> Vec<SessionExperimentAssignmentRecord> {
        let mut meta = sample_session(id, OWNER, "claude-code");
        meta.created_at_ms = Some(1_700_000_000_000);
        self.store
            .insert_session_with_enrollment(&meta, Some(&ready()))
            .await
            .unwrap()
    }
}

fn ready() -> SessionEnrollmentInput {
    let mut input = SessionEnrollmentInput {
        enabled: true,
        ..Default::default()
    };
    for key in ["matrix_mcp:legacy_hybrid", "matrix_mcp:direct_v1"] {
        let ready = EndpointReadiness::ready();
        input.endpoint_readiness.insert(key.into(), ready);
    }
    input
}

fn floors(max_active_experiments: usize) -> ExperimentPolicyFloors {
    ExperimentPolicyFloors {
        enabled: true,
        max_active_experiments,
        hard_min_sessions_per_arm: 5,
        hard_min_days: 1,
        hard_srm_alpha: 0.001,
    }
}

fn spec(at: usize, variant: usize) -> ExperimentSpec {
    let layer = LAYERS[at];
    serde_json::from_value(json!({
        "schema": 1,
        "id": IDS[at],
        "name": "Moves",
        "description": format!("variant {variant}"),
        "layer": layer,
        "seed": "seed",
        "allocation_mode": "fixed",
        "targeting": {
            "providers": ["codex", "claude-code"],
            "machines": ["hawk"],
            "origins": ["web"],
            "exclude_system_sessions": true,
            "fork_policy": "inherit_non_randomized",
            "continuation_policy": "baseline_unassigned"
        },
        "preregistration": {
            "primary_metric": "tokens_per_turn_ratio",
            "primary_direction": "lower_is_better",
            "min_relative_gain": 0.1,
            "planned_cells": [{"provider": "codex", "model": "*"}],
            "horizon_days": 7,
            "min_sessions_per_arm": 25,
            "min_sessions_per_cell_arm": 10,
            "non_inferiority_margin": 0.05,
            "monitoring_mode": "fixed_horizon"
        },
        "arms": [
            {"id": "a_control", "role": "control", "weight_bps": 5000,
             "overrides": overrides(layer, 0)},
            {"id": "b_treatment", "role": "treatment", "weight_bps": 5000,
             "overrides": overrides(layer, 1)}
        ],
        "guardrails": {
            "rolling_window_minutes": 60,
            "min_distinct_sessions_per_arm": 5,
            "min_calls_per_arm": 30,
            "max_discovery_failure_rate": 0.02,
            "max_error_rate_delta_pp": 15.0,
            "max_p95_latency_ratio": 3.0,
            "min_p95_latency_abs_delta_ms": 1500,
            "persistence_windows": 2
        }
    }))
    .unwrap()
}

/// Without the times, which differ between two stores.
fn timeless(value: Value) -> Value {
    match value {
        Value::Object(map) => map
            .into_iter()
            .map(|(key, value)| {
                let value = if key.ends_with("_ms") && value.is_number() {
                    json!(0)
                } else {
                    timeless(value)
                };
                (key, value)
            })
            .collect(),
        Value::Array(values) => values.into_iter().map(timeless).collect(),
        Value::String(text) => match serde_json::from_str::<Value>(&text) {
            Ok(inner @ Value::Object(_)) => timeless(inner),
            _ => Value::String(text),
        },
        other => other,
    }
}

fn told<T: serde::Serialize>(answer: anyhow::Result<T>) -> Value {
    match answer {
        Ok(value) => json!({"ok": value}),
        Err(error) => json!({"error": error.to_string()}),
    }
}

/// Everything that can be read, as the API gets it.
async fn reads(store: &Store, sessions: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for owner in [OWNER, OTHER] {
        for state in [None, Some(ExperimentState::Paused)] {
            let list = store.list_experiments(owner, state, None, 50, 0);
            out.push(told(list.await));
        }
        let second = store.list_experiments(owner, None, None, 1, 1);
        out.push(told(second.await));
        out.push(told(
            store.list_experiment_proposals(owner, None, None).await,
        ));
        let pending = Some(ProposalState::Pending);
        let list = store.list_experiment_proposals(owner, Some(IDS[0]), pending);
        out.push(told(list.await));
        for id in IDS {
            out.push(told(store.get_experiment(owner, id).await));
            out.push(told(store.get_experiment_revision(owner, id, 2).await));
            out.push(told(store.list_experiment_audit_log(owner, id, 200).await));
            out.push(told(store.list_experiment_audit_log(owner, id, 2).await));
            out.push(told(
                store.list_experiment_decision_snapshots(owner, id).await,
            ));
            let list = store.list_experiment_assignments(owner, id, None, None, 200, 0);
            out.push(told(list.await));
            let report = store.compute_experiment_metrics_report(
                owner,
                id,
                "live",
                None,
                floors(2),
                false,
                Some(i64::MAX / 2),
            );
            out.push(told(report.await));
        }
    }
    out.push(told(store.list_running_experiments_all_owners().await));
    out.push(told(
        store.list_active_session_experiment_assignments().await,
    ));
    let audit = store.experiment_transitions(3, 20).await.unwrap();
    out.extend(audit.into_iter().map(|row| {
        json!({
            "id": row.id, "experiment": row.experiment_id, "revision": row.after_revision,
            "action": row.action, "ts_ms": row.ts_ms,
        })
    }));
    for session in 0..sessions {
        let id = format!("sess-{session}");
        out.push(told(store.list_session_experiment_assignments(&id).await));
        for layer in &LAYERS[1..] {
            let layer = ExperimentLayer::parse(layer).unwrap();
            let fences = store.active_safety_fences_for_session(&id, layer).await;
            out.push(told(fences));
            let admission = store
                .effective_session_experiment_admission(&id, layer)
                .await;
            out.push(told(admission.map(|admission| match admission {
                SessionExperimentAdmission::Active(row) => json!(row),
                other => format!("{other:?}").into(),
            })));
        }
    }
    out
}

/// One random change, the same for each store.
struct Step {
    action: usize,
    at: usize,
    owner: &'static str,
    stale: i64,
    number: usize,
    proposal: usize,
    operation: usize,
    capacity: usize,
    enrollment: SessionEnrollmentInput,
    provider: &'static str,
    forked: bool,
    session: usize,
}

impl Step {
    fn new(numbers: &mut Numbers, number: usize, sessions: usize, proposed: &[usize]) -> Self {
        let known: Vec<_> = (2..4).map(|at| (IDS[at].to_owned(), at - 2)).collect();
        let mut enrollment = enrollment(numbers, &known);
        enrollment
            .endpoint_readiness
            .extend(ready().endpoint_readiness);
        if let Some(pin) = &mut enrollment.debug_pin {
            pin.arm_id = "b_treatment".into();
        }
        Self {
            action: numbers.below(20),
            at: numbers.below(4),
            owner: if numbers.percent(94) { OWNER } else { OTHER },
            stale: i64::from(numbers.percent(8)),
            number,
            // Mostly a proposal that exists, and one of the last.
            proposal: match proposed.len().checked_sub(1 + numbers.below(4)) {
                Some(at) if numbers.percent(95) => proposed[at],
                _ => number,
            },
            operation: number.saturating_sub(numbers.below(3)),
            capacity: 1 + numbers.below(3),
            enrollment,
            provider: numbers.pick(&["codex", "claude-code", "grok"]),
            forked: numbers.percent(20),
            session: numbers.below(sessions.max(1)),
        }
    }

    async fn take(&self, store: &Store) -> Value {
        let id = IDS[self.at];
        let current = store.get_experiment(OWNER, id).await.unwrap();
        let revision = current.as_ref().map_or(1, |row| row.revision) + self.stale;
        let reason = format!("step {}", self.number);
        match self.action {
            0 | 1 => {
                let spec = spec(self.at, self.number);
                let created = store.create_experiment(
                    self.owner,
                    &spec,
                    floors(8),
                    HUMAN,
                    None,
                    PRINCIPAL,
                    None,
                    &reason,
                );
                told(created.await)
            }
            2 => {
                let spec = spec(self.at, self.number);
                let updated = store.update_experiment_draft(
                    self.owner,
                    revision,
                    &spec,
                    floors(8),
                    HUMAN,
                    Some("sess-asker"),
                    PRINCIPAL,
                    Some("op"),
                    &reason,
                );
                told(updated.await)
            }
            3..=6 => self.propose(store, revision, current.as_ref()).await,
            7..=11 => {
                let input = CommitProposalInput {
                    proposal_id: format!("prop-{}", self.proposal),
                    owner_user_id: self.owner.into(),
                    approver_kind: HUMAN,
                    operation_id: format!("commit-{}", self.operation),
                    reason,
                    floors: floors(self.capacity),
                };
                told(store.commit_experiment_proposal(&input).await)
            }
            12 => {
                let proposal = format!("prop-{}", self.proposal);
                let rejected =
                    store.reject_experiment_proposal(self.owner, &proposal, HUMAN, &reason);
                told(rejected.await)
            }
            13 => {
                let paused = store.pause_experiment(
                    self.owner,
                    id,
                    self.number.is_multiple_of(2).then_some(revision),
                    HUMAN,
                    None,
                    PRINCIPAL,
                    None,
                    &reason,
                );
                told(paused.await)
            }
            14 => {
                let fenced = json!({"tool": "write"});
                let halted = store.halt_experiment_safety(
                    self.owner,
                    id,
                    &fenced,
                    ExperimentActorKind::AutoGuardrail,
                    None,
                    PRINCIPAL,
                    &reason,
                );
                told(halted.await)
            }
            15 | 16 => {
                let session = format!("sess-{}", self.session);
                let at = 1_700_000_000_000;
                told(if self.action == 15 {
                    store
                        .mark_session_assignment_exposed(&session, at, id)
                        .await
                } else {
                    store
                        .mark_session_assignment_unexposed(&session, at, id)
                        .await
                })
            }
            _ => panic!("sessions are created by the caller"),
        }
    }

    async fn propose(
        &self,
        store: &Store,
        revision: i64,
        current: Option<&ExperimentRecord>,
    ) -> Value {
        use ExperimentState as S;
        use ProposalAction as A;
        // Mostly what the state allows, and sometimes not.
        let transition_action = match (self.number % 9, current.map(|row| row.state)) {
            (0, _) => A::SetWeights,
            (1, _) | (_, Some(S::HaltedSafety)) => A::ClearSafetyFence,
            (2, _) => A::Conclude,
            (3 | 4, _) | (_, Some(S::Paused)) => A::Resume,
            _ => A::Start,
        };
        let digest = current.map(|row| row.spec_sha256.clone());
        let input = CreateProposalInput {
            proposal_id: format!("prop-{}", self.number),
            experiment_id: IDS[self.at].into(),
            owner_user_id: self.owner.into(),
            expected_revision: revision,
            spec_sha256: digest.unwrap_or_else(|| "0".repeat(64)),
            transition_action,
            payload_json: json!({"winner_arm": "b_treatment"}).to_string(),
            proposer_kind: ExperimentActorKind::AgentMcp,
            proposer_session_id: Some("sess-asker".into()),
            origin_principal_json: PRINCIPAL.into(),
        };
        told(store.create_experiment_proposal(&input).await)
    }

    async fn insert(&self, store: &Store, session: usize) -> Value {
        let mut meta = sample_session(&format!("sess-{session}"), OWNER, self.provider);
        meta.created_at_ms = Some(1_700_000_000_000);
        meta.forked_from = self.forked.then(|| "sess-0".into());
        let made = store
            .insert_session_with_enrollment(&meta, Some(&self.enrollment))
            .await;
        told(made)
    }
}

/// The same changes get the same answers in the main Store, in the ledger,
/// after a restart in each, and back in the main Store. A move changes no
/// answer at all.
async fn both_places(url: Option<&str>) {
    let (mut moved, stays) = (Host::new(url).await, Host::new(None).await);
    let ledger = moved.ledger();
    let mut numbers = Numbers(13);
    let (mut sessions, mut number) = (0, 0);
    let mut seen = std::collections::BTreeSet::new();
    let mut proposed = Vec::new();
    for phase in 0..6 {
        for _ in 0..120 {
            number += 1;
            let step = Step::new(&mut numbers, number, sessions, &proposed);
            let answers = if step.action >= 17 {
                sessions += 1;
                [
                    step.insert(&moved.store, sessions - 1).await,
                    step.insert(&stays.store, sessions - 1).await,
                ]
            } else {
                // Two rows with one time have no order.
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                [step.take(&moved.store).await, step.take(&stays.store).await]
            };
            let [a, b] = answers.map(timeless);
            assert_eq!(a, b, "phase {phase} step {number}");
            let ending = a["error"].as_str().unwrap_or("ok");
            seen.insert(format!("{} {ending}", step.action));
            if (3..=6).contains(&step.action) && ending == "ok" {
                proposed.push(number);
            }
        }
        let before = reads(&moved.store, sessions).await;
        let other = reads(&stays.store, sessions).await;
        for (a, b) in before.iter().zip(&other) {
            assert_eq!(timeless(a.clone()), timeless(b.clone()), "phase {phase}");
        }
        match phase {
            0 | 4 => {
                moved.move_there(&ledger).await.unwrap();
                assert_eq!(moved.mark().await.as_deref(), Some("moved"));
            }
            2 => {
                moved.store.return_experiments(&ledger).await.unwrap();
                assert_eq!(moved.mark().await, None);
            }
            _ => {
                moved.restart().await;
                moved.locate().await;
                assert_eq!(reads(&moved.store, sessions).await, before);
                moved.store.connect_experiments(&ledger).await.unwrap();
            }
        }
        assert_eq!(reads(&moved.store, sessions).await, before, "phase {phase}");
    }
    let seen: Vec<_> = seen.into_iter().collect();
    let seen = seen.join("\n");
    let missing: Vec<_> = [
        "7 ok",
        "12 ok",
        "13 ok",
        "14 ok",
        "15 ok",
        "revision_conflict",
        "invalid_state_transition",
        "layer_already_has_running_experiment",
        "max_active_experiments_reached",
        "operation_id_conflict",
        "proposal_not_pending",
        "fixed_allocation_only_in_v1",
    ]
    .into_iter()
    .filter(|answer| !seen.contains(answer))
    .collect();
    assert!(missing.is_empty(), "never {missing:?}:\n{seen}");
}

#[tokio::test]
async fn both_places_give_the_same_answers() {
    both_places(None).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_experiments_move_there_and_back() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    both_places(Some(&url)).await;
}

async fn started(host: &Host) -> String {
    super::tests::start_experiment_for_test(&host.store, OWNER, &spec(0, 0), "first").await
}

async fn halt(host: &Host, id: &str) {
    let (store, all) = (&host.store, json!({}));
    let halted = store.halt_experiment_safety(OWNER, id, &all, HUMAN, None, PRINCIPAL, "stop");
    halted.await.unwrap();
}

/// The copy in the main Store can miss a stop. A session that is created then
/// is still fenced, and stays so after the experiment is cleared.
#[tokio::test]
async fn a_stop_reaches_a_session_that_did_not_see_it() {
    let host = Host::new(None).await;
    let (store, ledger) = (&host.store, host.ledger());
    let id = started(&host).await;
    host.move_there(&ledger).await.unwrap();
    store
        .execute_for_test(
            "CREATE TRIGGER broken BEFORE UPDATE ON experiments \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .await
        .unwrap();
    halt(&host, &id).await;
    assert_eq!(host.insert("late").await.len(), 1);
    let fenced = SessionExperimentAdmission::Fenced;
    let layer = ExperimentLayer::MatrixMcp;
    let admission = || store.effective_session_experiment_admission("late", layer);
    assert_eq!(admission().await.unwrap(), fenced);

    // A start repairs the copy.
    store.execute_for_test("DROP TRIGGER broken").await.unwrap();
    host.locate().await;
    store.connect_experiments(&ledger).await.unwrap();
    assert!(host.insert("next").await.is_empty());

    let halted = store.get_experiment(OWNER, &id).await.unwrap().unwrap();
    store
        .create_experiment_proposal(&CreateProposalInput {
            proposal_id: "clear".into(),
            experiment_id: id.clone(),
            owner_user_id: OWNER.into(),
            expected_revision: halted.revision,
            spec_sha256: halted.spec_sha256,
            transition_action: ProposalAction::ClearSafetyFence,
            payload_json: "{}".into(),
            proposer_kind: HUMAN,
            proposer_session_id: None,
            origin_principal_json: PRINCIPAL.into(),
        })
        .await
        .unwrap();
    store
        .commit_experiment_proposal(&CommitProposalInput {
            proposal_id: "clear".into(),
            owner_user_id: OWNER.into(),
            approver_kind: HUMAN,
            operation_id: "clear".into(),
            reason: "clear".into(),
            floors: floors(8),
        })
        .await
        .unwrap();
    assert_eq!(admission().await.unwrap(), fenced);
    store.return_experiments(&ledger).await.unwrap();
    assert_eq!(admission().await.unwrap(), fenced);
}

/// A host that could go back to a release from before the format refuses, and
/// so does a running experiment.
#[tokio::test]
async fn nothing_moves_before_the_host_allows_it_or_while_an_experiment_runs() {
    let host = Host::new(None).await;
    let ledger = host.ledger();
    let path = floor(host.dir.path(), ledger_format::EXPERIMENTS - 1);
    let refused = host
        .store
        .move_experiments(&host.home(), &ledger, &path)
        .await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "rollback_release_unverified"
    );
    let refused = host.move_there(&ledger).await.unwrap_err().to_string();
    assert_eq!(refused, "rollback_release_unverified");
    assert_eq!(host.mark().await, None);

    floor(host.dir.path(), ledger_format::EXPERIMENTS);
    let id = started(&host).await;
    let (home, store) = (host.home(), &host.store);
    let refused = store.move_experiments(&home, &ledger, &path).await;
    assert!(refused.unwrap_err().to_string().contains(&id));
    assert_eq!(host.mark().await, None);
    let paused = store.pause_experiment(OWNER, &id, None, HUMAN, None, PRINCIPAL, None, "x");
    paused.await.unwrap();
    store.move_experiments(&home, &ledger, &path).await.unwrap();
    assert_eq!(host.mark().await.as_deref(), Some("moved"));
}

#[tokio::test]
async fn a_move_that_fails_leaves_one_place() {
    for (point, arrives) in [
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let host = Host::new(None).await;
        let ledger = host.ledger();
        let id = started(&host).await;
        host.insert("sess-0").await;
        let before = reads(&host.store, 1).await;
        let there = failing_at(point, host.move_there(&ledger)).await;
        assert_eq!(there.is_ok(), arrives, "{point}");
        assert_eq!(host.mark().await.is_some(), arrives, "{point}");
        assert_eq!(reads(&host.store, 1).await, before);
        host.move_there(&ledger).await.unwrap();
        halt(&host, &id).await;
        let before = reads(&host.store, 1).await;
        if point != "after the mark" {
            let back = failing_at(point, host.store.return_experiments(&ledger)).await;
            assert_eq!(back.is_ok(), arrives, "{point}");
            assert_eq!(host.mark().await.is_none(), arrives, "{point}");
            assert_eq!(reads(&host.store, 1).await, before);
        }
        // A process that ends between two steps leaves this mark.
        host.store
            .set_moved_mark::<ExperimentTables>(Some("moving"))
            .await
            .unwrap();
        host.locate().await;
        host.store.connect_experiments(&ledger).await.unwrap();
        assert_eq!(reads(&host.store, 1).await, before);
    }
}

/// An assignment that is not known is an error, never none. The creation of a
/// session does not need the ledger.
#[tokio::test]
async fn definitions_that_moved_and_are_not_readable_are_lost() {
    for damage in ["missing", "damaged", "no home"] {
        let mut host = Host::new(None).await;
        let ledger = host.ledger();
        let id = started(&host).await;
        assert_eq!(host.insert("sess-0").await.len(), 1);
        host.move_there(&ledger).await.unwrap();
        drop(ledger);
        host.restart().await;
        let store = &host.store;
        for suffix in ["-wal", "-shm", ""] {
            let file = host.home().join(format!("home.sqlite3{suffix}"));
            let _ = std::fs::remove_file(&file);
            if suffix.is_empty() && damage == "damaged" {
                std::fs::write(&file, "not a database, not at all").unwrap();
            }
        }
        let home = (damage != "no home").then(|| host.home());
        store.locate_experiments(home).await.unwrap();
        let layer = ExperimentLayer::MatrixMcp;
        for session in ["sess-0", "without"] {
            let list = store.list_session_experiment_assignments(session).await;
            assert!(list.is_err());
            let admission = store.effective_session_experiment_admission(session, layer);
            assert!(admission.await.is_err());
            let fences = store.active_safety_fences_for_session(session, layer);
            assert!(fences.await.is_err());
        }
        assert!(store.get_experiment(OWNER, &id).await.is_err());
        let list = store.list_experiments(OWNER, None, None, 50, 0).await;
        assert!(list.is_err());
        let stop = store.pause_experiment(OWNER, &id, None, HUMAN, None, PRINCIPAL, None, "x");
        assert!(stop.await.is_err());
        assert_eq!(host.insert("sess-1").await.len(), 1);
        assert_eq!(host.mark().await.as_deref(), Some("moved"));
    }
}

/// A start without the ledger goes on with the copy, fences included, and the
/// same process finds the definitions once the ledger can be read.
#[tokio::test]
async fn a_ledger_that_can_be_read_again_needs_no_restart() {
    let mut host = Host::new(None).await;
    let ledger = host.ledger();
    let id = started(&host).await;
    host.insert("sess-0").await;
    host.move_there(&ledger).await.unwrap();
    halt(&host, &id).await;
    let before = reads(&host.store, 1).await;
    drop(ledger);
    host.restart().await;
    let path = host.home().join("home.sqlite3");
    // The log would still answer, so all of it goes into the file first.
    let folded = rusqlite::Connection::open(&path).unwrap();
    folded
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    drop(folded);
    let file = std::fs::read(&path).unwrap();
    std::fs::write(&path, "not a database, not at all").unwrap();
    host.locate().await;
    let store = &host.store;
    let active = store.list_active_session_experiment_assignments().await;
    let active = active.unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].exposure_state, ExposureState::Fenced);
    for error in [
        store.get_experiment(OWNER, &id).await.unwrap_err(),
        store
            .list_session_experiment_assignments("sess-0")
            .await
            .unwrap_err(),
        store.delete_user(OWNER).await.unwrap_err(),
    ] {
        assert!(error.is::<crate::store::LedgerUnavailable>(), "{error:#}");
    }
    assert!(store.user_by_id(OWNER).await.unwrap().is_some());
    std::fs::write(&path, file).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(reads(store, 1).await, before);
}

/// Wherever the deletion of a user ends, the next start has either all of his
/// experiments with him, or none.
#[tokio::test]
async fn deleting_a_user_deletes_his_experiments_in_the_ledger() {
    deletion_of_a_user(None).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_deleting_a_user() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    deletion_of_a_user(Some(&url)).await;
}

async fn deletion_of_a_user(url: Option<&str>) {
    let mut host = Host::new(url).await;
    let ledger = host.ledger();
    for (at, point) in [
        "none",
        "before the user is deleted",
        "after the user is deleted",
    ]
    .into_iter()
    .enumerate()
    {
        if host.store.user_by_id(OWNER).await.unwrap().is_none() {
            create_owner(&host.store, OWNER, "owner").await;
        }
        started(&host).await;
        host.insert(&format!("sess-{at}")).await;
        let other = spec(2, 1);
        host.store
            .create_experiment(OTHER, &other, floors(8), HUMAN, None, PRINCIPAL, None, "x")
            .await
            .unwrap();
        host.move_there(&ledger).await.unwrap();
        let last = host.store.experiment_transitions(0, 100).await.unwrap();
        let last = last.last().unwrap().id;

        let deleted = failing_at(point, host.store.delete_user(OWNER)).await;
        assert_eq!(deleted.is_ok(), point == "none");
        host.restart().await;
        host.locate().await;
        host.store.connect_experiments(&ledger).await.unwrap();
        let store = &host.store;
        let stays = point == "before the user is deleted";
        assert_eq!(store.user_by_id(OWNER).await.unwrap().is_some(), stays);
        let own = store.list_experiments(OWNER, None, None, 50, 0).await;
        assert_eq!(own.unwrap().len(), usize::from(stays));
        let proposals = store.list_experiment_proposals(OWNER, None, None).await;
        assert_eq!(!proposals.unwrap().is_empty(), stays);
        let others = store.list_experiments(OTHER, None, None, 50, 0).await;
        assert_eq!(others.unwrap().len(), 1);
        let create = |owner: &'static str| {
            let spec = spec(3, 1);
            async move {
                store
                    .create_experiment(owner, &spec, floors(8), HUMAN, None, PRINCIPAL, None, "x")
                    .await
            }
        };
        if stays {
            store.delete_user(OWNER).await.unwrap();
        }
        let refused = create(OWNER).await.unwrap_err().to_string();
        assert_eq!(refused, format!("unknown user {OWNER}"));
        // An ID of the audit log is never used again, here or back there.
        create(OTHER).await.unwrap();
        let rows = store.experiment_transitions(last, 100).await.unwrap();
        assert_eq!(rows.first().unwrap().id, last + 1);
        store.return_experiments(&ledger).await.unwrap();
        store
            .pause_experiment(OTHER, IDS[3], None, HUMAN, None, PRINCIPAL, None, "x")
            .await
            .unwrap_err();
        let kept = store.list_experiments(OTHER, None, None, 50, 0).await;
        assert_eq!(kept.unwrap().len(), 2);
        store.delete_user(OTHER).await.unwrap();
        create_owner(store, OTHER, "other").await;
    }
}
