//! Each function that refuses a prompt between the commit of the actor and the
//! frame to the Machine. The rows are those of "What holds a prompt" in the
//! design (`chg-n24pzc-hub-sunset`). A row that names the test below and has
//! a function without a case here fails it.
use std::{collections::BTreeSet, panic::AssertUnwindSafe};

use futures::FutureExt as _;
use serde_json::json;
use tokio::runtime::Handle;

use super::*;
use crate::{
    core::{Hub, SessionMeta, SessionOrigin},
    execution_environment::ExecutionBinding,
    machine_protocol::{MachineCapacity, MachineEvent},
    project_placement::{Mode, Policy},
    server::{
        AgentCommand, PluginFenceState,
        claude_safety_tests::{
            cleared::{on_its_source_root, stopped_after_a_clear},
            launch,
            login::{self, MACHINE},
        },
        session_reclaim,
    },
    store::admission_ledger::{
        NewP10Reservation, P10FreezeRequest, P10HardKind, P10ReservationKey,
        P10ReservationTransition,
    },
    supervisor::p10::{P10_CAP_DELIVER, P10_SCOPE_GLOBAL},
};

const SPEC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../specs/changes/chg-n24pzc-hub-sunset/spec.md"
);
const NAME: &str = "a_refusal_before_the_frame_brings_the_prompt_back";
const S: &str = "s";

/// Row, refusing function, a part of the reason, and whether a person's
/// request outlives it as in the Hub.
#[rustfmt::skip]
const CASES: &[(&str, &str, &str, bool)] = &[
    ("H24", "resource_block", "Machine is draining", true),
    ("H24", "memory_wait", "waiting for memory", true),
    ("H24", "admit", "maintenance is finishing", true),
    ("H26", "resume", "preparing the workspace", true),
    ("H26", "refuse_unprepared_workspace", "preparing the workspace", true),
    ("H27", "check_sync_dispatch_gates_locked", "came back before it reached the agent", true),
    ("H29", "dispatch_one", "colocated_admission_unavailable", false),
    ("H29", "dispatch_one: not prepared", "came back before it reached the agent", true),
    ("H30", "admit_dispatch", "pending_policy_intent", false),
    ("H30", "verify_required", "required_mcp_missing", false),
    ("H31", "before_dispatch", "account", true),
    ("H31", "handoff_refusal", "other sessions of this account start first", true),
    ("H31", "revival_gate", "account", true),
    ("H32", "preflight", "Machine policy does not permit execution dispatch", false),
    ("H32", "preflight: not connected", "the execution Machine is not ready", true),
    ("H32", "try_queue", "Machine", true),
    ("H33", "claim_carrier_in", "Linked context could not be recorded", false),
    ("H37", "dispatch_with_p10_guard", "admission_frozen", false),
    ("H38", "waits_for_agent", "came back before it reached the agent", true),
    ("H39", "check_delivery_readiness", "restor", false),
    ("H40", "check_delivery_readiness", "finishing hibernation", true),
    ("H41", "authorize_prompt_delivery", "controlled by its parent's managed call", false),
];

/// Behind an equal or stricter check of the same way, so no prompt gets there
/// with this condition unless it changes in between. Asked directly.
const DIRECT: &[(&str, &str, &str)] = &[
    (
        "H29",
        "refuse_colocated_launch",
        "colocated_admission_unavailable",
    ),
    ("H32", "start_session", "execution environment was lost"),
];

/// Decides on a `Drain` only, never on a prompt that is on its way.
const DRAINS: &[(&str, &str)] = &[("H26", "retry_blocked"), ("H27", "retry_blocked")];

fn binding(managed: bool) -> ExecutionBinding {
    let record = if managed {
        json!({
            "schema": 1, "phase": "managed_child", "session_id": S,
            "parent_session_id": "parent", "machine_id": MACHINE, "workspace_id": "project",
            "cwd": "/tasks/matrix", "profile": "read_only_v1",
        })
    } else {
        json!({
            "schema": crate::execution_environment::EXECUTION_BINDING_SCHEMA,
            "id": "binding", "revision": 1,
            "runtime": {"machine_id": MACHINE, "cwd": "/tasks/matrix"},
            "environment": {
                "machine_id": "elsewhere", "id": "environment", "incarnation": "lost",
                "executor_digest": format!("sha256:{}", "e".repeat(64)),
                "protocol": crate::execution_environment::EXECUTION_PROTOCOL,
            },
            "workspace": {
                "id": "project", "worktree_id": S,
                "source_path": "/src/project", "cwd": "/tasks/matrix",
            },
            "access": "project",
        })
    };
    ExecutionBinding::from_record(record)
}

fn colocated(schema: u32) -> ExecutionBinding {
    ExecutionBinding::from_record(json!({
        "schema": schema, "phase": "colocated_pending_v1", "preparation_id": "prepare",
        "session_id": S, "machine_id": MACHINE, "workspace_id": "repo",
        "source_path": "/tasks/matrix", "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
    }))
}

/// The session's Provider release supports the environment it is bound to.
fn runs_elsewhere(meta: &mut SessionMeta) {
    let bound = meta.execution_binding.as_ref().unwrap().decode().unwrap();
    let mut behavior = crate::provider::legacy_behavior("codex");
    let execution = json!({
        "interface": "jsonrpc_v1", "executor_digests": [bound.environment.executor_digest],
    });
    behavior.execution = Some(serde_json::from_value(execution).unwrap());
    meta.provider_behavior = Some(behavior);
    meta.provider_version = "1.0.0".into();
    meta.provider_generation_digest = format!("sha256:{}", "a".repeat(64));
    meta.require_runtime_launch().unwrap();
}

fn on_its_source(meta: &mut SessionMeta) {
    meta.origin = SessionOrigin::Web;
    meta.workspace_id = Some("project".into());
    meta.workspace_source_path = Some(meta.cwd.clone());
}

/// Do something when the worker is about to be woken: after every check of the
/// preparation, and before the last ones.
fn when_woken(hub: &HubController, act: impl Fn() + Send + Sync + 'static) {
    let supervisor = &hub.state().supervisor;
    supervisor.set_wake_admission(Arc::new(move |_| {
        act();
        Ok(Box::new(()))
    }));
}

/// The account is refused while a prompt passes its last checks.
fn hold_when_woken(hub: &HubController) {
    let state = Arc::downgrade(hub.state());
    when_woken(hub, move || {
        let state = state.upgrade().unwrap();
        tokio::task::block_in_place(|| {
            Handle::current().block_on(hold_account(&state, S));
        });
    });
}

fn linked(hub: &Hub, context: serde_json::Value) {
    hub.load_settings(vec![(crate::session_context::key(S), context)]);
}

async fn low_on_memory(hub: &HubController) -> Box<dyn std::any::Any> {
    let control = &hub.state().machine_control;
    let (sender, commands) = tokio::sync::mpsc::unbounded_channel();
    let connection = control.install(MACHINE.into(), MACHINE.into(), true, 70, sender);
    let resources = json!({
        "memory_total_bytes": 1, "memory_available_bytes": 1, "swap_total_bytes": 0,
        "swap_free_bytes": 0, "load_1m_milli": 0, "cpu_count": 1, "disk_total_bytes": 100,
        "disk_available_bytes": 100, "uptime_seconds": 1,
    });
    let event = MachineEvent::HostResources {
        resources: serde_json::from_value(resources).unwrap(),
        observed_at_ms: chrono::Utc::now().timestamp_millis(),
    };
    control.record_remote(&connection, event);
    Box::new(commands)
}

/// Set the condition up and return the session, and what has to live on.
async fn arrange(
    hub: &HubController,
    machine: &Machine,
    row: &str,
    function: &str,
) -> (&'static str, Box<dyn std::any::Any>) {
    let state = hub.state();
    let mut keep: Box<dyn std::any::Any> = Box::new(());
    match (row, function) {
        ("H31", _) => hub.add_session(S).await,
        ("H30", "verify_required") => {
            keep = Box::new(launch::register(hub, true).await);
            let key = format!(
                "{}{}",
                crate::model::settings_keys::SESSION_MCP_BINDINGS_PREFIX,
                launch::SESSION
            );
            state.hub.load_settings(vec![(key, Value::Null)]);
            return (launch::SESSION, keep);
        }
        _ => {
            let change = |meta: &mut SessionMeta| match (row, function) {
                ("H26", _) => on_its_source(meta),
                ("H29", "dispatch_one") => meta.execution_binding = Some(colocated(2)),
                ("H29", _) => meta.execution_binding = Some(colocated(1)),
                ("H32", "preflight" | "preflight: not connected") => {
                    meta.execution_binding = Some(binding(false))
                }
                ("H38", _) => meta.continued_from = Some("before".into()),
                ("H41", _) => meta.execution_binding = Some(binding(true)),
                _ => {}
            };
            hub.add_changed_session(PROVIDER, S, change).await;
        }
    }
    let crashed = |detail: &str| {
        (state.hub).set_status(S, crate::agent_model::Status::Crashed, Some(detail.into()));
    };
    match (row, function) {
        ("H24", "resource_block") => {
            let capacity = MachineCapacity {
                max_sessions: 100,
                draining: true,
            };
            (state.session_maintenance).observe_capacity(MACHINE, capacity);
        }
        ("H24", "memory_wait") => keep = low_on_memory(hub).await,
        ("H24", "admit") => {
            let deciding = session_reclaim::decisions(MACHINE);
            keep = Box::new(deciding.lock_owned().await);
        }
        ("H26", "resume") => crashed("the preparation failed"),
        ("H26", _) => {
            let hub_ = state.hub.clone();
            when_woken(hub, move || {
                hub_.set_status(S, crate::agent_model::Status::Starting, None);
            });
        }
        ("H27", _) => {
            let key = (MACHINE.to_owned(), PROVIDER.to_owned());
            let mut fences = state.plugin_lifecycle_fences.write();
            fences.insert(key, PluginFenceState::Uninstalling);
        }
        ("H30", _) => {
            let store = hub.store();
            let account = login::profile(&store).await.account_id;
            launch::generate(state, account.as_str()).await;
            let intent = format!(
                "INSERT INTO session_policy_intents SELECT '{S}', owner_user_id, agent_id, \
                 revision, 1, '[]' FROM agent_revisions LIMIT 1"
            );
            store.execute_for_test(&intent).await.unwrap();
        }
        ("H31", "before_dispatch") => hold_account(state, S).await,
        ("H31", "handoff_refusal") => {
            // The start of the process counts as one of the account.
            hub.pace_starts(Duration::ZERO);
            hub.add_session("first").await;
            hub.submit("first", "first", "first").await;
            assert!(machine.wait_for(1).await, "{}", hub.explain().await);
            hub.pace_starts(Duration::from_secs(600));
        }
        ("H31", _) => hold_when_woken(hub),
        ("H32", "preflight") => {
            let placement = &state.project_placement;
            let own_projects_only = Policy {
                agent_mode: Mode::Local,
                hosts_projects: true,
                remote_targets: None,
            };
            let revision = placement.snapshot().revision;
            let machine = MACHINE.to_owned();
            (placement.update(&revision, machine, own_projects_only, false)).unwrap();
        }
        ("H32", "try_queue") => {
            hub.submit(S, "before", "before").await;
            assert!(machine.wait_for(1).await, "{}", hub.explain().await);
            machine.finish_all();
            while state.hub.status(S) != Some(crate::agent_model::Status::Running) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            // The last thing asked before the prompt goes to the connection.
            let runtime = state.runtime_router.runtime(MACHINE).unwrap();
            let gate = move |_: &str| {
                runtime.disconnect();
                Ok(())
            };
            state.supervisor.set_launch_gate(Arc::new(gate));
        }
        ("H33", _) => linked(
            &state.hub,
            json!({
                "revision": 1, "applied_revision": 1,
                "waiting": [{"session_id": "source", "before": 3}],
            }),
        ),
        ("H37", _) => {
            let freeze = P10FreezeRequest {
                scope: P10_SCOPE_GLOBAL.into(),
                capability: P10_CAP_DELIVER.into(),
                reason: "test".into(),
                in_flight_drained: true,
                min_reader_schema: 1,
                now_ms: 1,
            };
            hub.store().p10_freeze_admission(&freeze).await.unwrap();
        }
        ("H38", _) => linked(
            &state.hub,
            json!({
                "revision": 1, "applied_revision": 1,
                "injection": {"cmid": "a", "sources": []},
            }),
        ),
        ("H39", _) => crashed("agent did not complete acp session/load"),
        ("H40", _) => state.runtime_router.runtime(MACHINE).unwrap().hibernate(S),
        _ => {}
    }
    (S, keep)
}

async fn refused_by(row: &str, function: &str, reason: &str, keeps_request: bool) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    let (session, _keep) = arrange(&hub, &machine, row, function).await;
    let before = machine.delivered().len();
    begin(&host, session).await;
    let mut request = decided(&host, session, "a").await;
    request.payload["requested"] = json!(true);
    let reply = ask(&handler(&hub, &host), request).await;
    let case = format!("{row} {function}: {:?}", reply.result);
    assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{case}");
    let said = reply.result["reason"].as_str().unwrap_or_default();
    assert!(said.contains(reason), "{case}");
    assert_eq!(reply.result[KEEPS_REQUEST], json!(keeps_request), "{case}");
    let account = matches!((row, function), ("H31", "before_dispatch" | "revival_gate"));
    assert_eq!(reply.result[ACCOUNT_REFUSED], json!(account), "{case}");
    // The Hub keeps nothing of it, and the slot is free again.
    let (queued, drafts, _) = hub.seen(session, "a");
    assert_eq!((queued, drafts), (0, 0), "{case}");
    assert!(!hub.hub().sends_actor_prompt(session), "{case}");
    assert!(!hub.hub().session_has_in_flight_prompt(session), "{case}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(machine.delivered().len(), before, "{case}: sent");
    hub.end(End::Crash).await;
}

async fn refused_directly(function: &str, reason: &str) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let lost = function == "start_session";
    let change = |meta: &mut SessionMeta| {
        meta.execution_binding = Some(if lost { binding(false) } else { colocated(2) });
        if lost {
            runs_elsewhere(meta);
        }
    };
    hub.add_changed_session(PROVIDER, S, change).await;
    if lost {
        hub.hub().mark_execution_lost(S, "lost");
    }
    let prompt = AgentCommand::Prompt(vec!["a".to_owned().into()], Some("a".into()), None);
    let refused = hub.state().supervisor.send_traced(S, prompt, None);
    let refused = refused.unwrap_err();
    assert!(refused.contains(reason), "{function}: {refused}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(machine.delivered().is_empty(), "{function}");
    assert!(machine.asked_to_start().is_empty(), "{function}");
    hub.end(End::Crash).await;
}

/// The refusing functions of each row of the design that names this test.
fn rows() -> BTreeSet<(String, String)> {
    let spec = std::fs::read_to_string(SPEC).unwrap();
    let mut found = BTreeSet::new();
    // "H" and a number; other tables have words there.
    let numbered = |line: &&str| {
        let rest = line.strip_prefix("| H");
        rest.is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    };
    for line in spec.lines().filter(numbered) {
        let cells: Vec<_> = line.split('|').map(str::trim).collect();
        if !cells[6].contains(&format!("`{NAME}`")) {
            continue;
        }
        for function in cells[3].split('`').skip(1).step_by(2) {
            let function = function.rsplit("::").next().unwrap();
            found.insert((cells[1].to_owned(), function.to_owned()));
        }
    }
    assert!(found.len() > 12, "the table of the design was not read");
    found
}

#[test]
fn every_refusal_of_the_design_has_a_case() {
    let mut cases = BTreeSet::new();
    for (row, function, ..) in CASES {
        let function = function.split(':').next().unwrap();
        cases.insert((row.to_string(), function.to_owned()));
    }
    let others = DIRECT.iter().map(|(row, function, _)| (*row, *function));
    for (row, function) in others.chain(DRAINS.iter().copied()) {
        cases.insert((row.to_owned(), function.to_owned()));
    }
    let rows = rows();
    let missing: Vec<_> = rows.difference(&cases).collect();
    let unknown: Vec<_> = cases.difference(&rows).collect();
    assert!(missing.is_empty(), "no case for {missing:?}");
    assert!(unknown.is_empty(), "not in the design: {unknown:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_before_the_frame_brings_the_prompt_back() {
    // Every case runs, so that one that fails does not hide the others.
    let mut failed = Vec::new();
    for (row, function, reason, keeps_request) in CASES {
        println!("{row} {function}");
        let case = refused_by(row, function, reason, *keeps_request);
        if AssertUnwindSafe(case).catch_unwind().await.is_err() {
            failed.push((row, function));
        }
    }
    for (row, function, reason) in DIRECT {
        println!("{row} {function}, directly");
        let case = refused_directly(function, reason);
        if AssertUnwindSafe(case).catch_unwind().await.is_err() {
            failed.push((row, function));
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}

/// The first prompt after a Clear that a restart interrupted replaces the worker
/// of the cleared conversation. Without a workspace it does not, although that
/// worker still runs, and the prompt comes back.
#[tokio::test]
async fn a_prompt_replaces_no_cleared_worker_before_the_workspace_is_there() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    stopped_after_a_clear(directory.path(), &machine, &[S], Some(PROVIDER)).await;
    on_its_source_root(directory.path()).await;

    let hub = HubController::start(directory.path(), &machine).await;
    let state = hub.state();
    let runtime = state.runtime_router.runtime(MACHINE).unwrap();
    assert!(runtime.has_cleared_worker(S));
    assert!(
        hub.hub()
            .session_info(S)
            .unwrap()
            .meta
            .on_workspace_source_root()
    );
    let host = home(directory.path()).await;
    begin(&host, S).await;
    let request = decided(&host, S, "a").await;
    let (launches, commands) = (machine.launches(), machine.commands());
    let hub_ = hub.hub();
    when_woken(&hub, move || {
        hub_.set_status(S, crate::agent_model::Status::Starting, None);
    });
    let prompts = handler(&hub, &host);
    let reply = ask(&prompts, request).await;
    assert_eq!(
        reply.outcome,
        EffectOutcome::NotApplied,
        "{:?}",
        reply.result
    );
    let said = reply.result["reason"].as_str().unwrap_or_default();
    assert!(said.contains("preparing the workspace"), "{said}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        machine.launches(),
        launches,
        "a worker on the source checkout"
    );
    assert_eq!(machine.commands(), commands, "the old worker was touched");
    assert_eq!(
        machine.delivered().len(),
        1,
        "the cleared agent has the prompt"
    );
    assert!(!hub.hub().session_has_in_flight_prompt(S));

    // With its workspace the same prompt leaves once, to a new worker.
    when_woken(&hub, || {});
    let prepared = directory.path().join("prepared").display().to_string();
    let publish = |hub: &Hub| hub.update_session_cwd(S, prepared);
    let supervisor = &hub.state().supervisor;
    supervisor.finish_session_preparation(S, publish).unwrap();
    let request = again(&host, S, Origin::Owner).await;
    let reply = ask(&prompts, request).await;
    assert_eq!(reply.outcome, EffectOutcome::Applied, "{:?}", reply.result);
    assert_eq!(machine.settled().await.len(), 2, "{}", hub.explain().await);
    assert_eq!(machine.launches(), launches + 1);
    assert_eq!(machine.overlapping(), 0);
    hub.end(End::Crash).await;
}

/// Through the lane: the prompt is the head of the actor's queue again, and it
/// leaves once when the owner asks after the condition is gone.
#[tokio::test]
async fn a_refused_prompt_waits_at_the_front_of_the_actors_queue() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session(S).await;
    let capacity = |draining| MachineCapacity {
        max_sessions: 100,
        draining,
    };
    let maintenance = &actors.hub.state().session_maintenance;
    maintenance.observe_capacity(MACHINE, capacity(true));
    give(&actors.host, S, "client/a", &submit("a")).await;
    give(&actors.host, S, "client/b", &submit("b")).await;
    actors.stage(S, None).await;
    let waiting = |host: &Host| {
        let queue = state(host, S).queue;
        queue
            .into_iter()
            .filter_map(|row| row.cmid)
            .collect::<Vec<_>>()
    };
    assert_eq!(waiting(&actors.host), ["a", "b"]);
    // The way is free, but nobody asked.
    maintenance.observe_capacity(MACHINE, capacity(false));
    assert!(machine.settled().await.is_empty(), "sent by itself");
    give(&actors.host, S, "client/again", &drain()).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    let sent = machine.settled().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].id, "a");
    assert_eq!(waiting(&actors.host), ["b"]);
    actors.end(End::Release).await;
}

/// The ledger was a copy, and a person left the session to its actor. The prompt
/// in it may have left long ago, so the lane does not send it, and it becomes a
/// draft. The next one waits for the person.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_from_before_a_hold_is_not_sent() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = Actors::start(directory.path(), &machine).await;
    actors.add_session(S).await;
    actors.stop_effects().await;
    give(&actors.host, S, "client/a", &submit("a")).await;
    give(&actors.host, S, "client/b", &submit("b")).await;
    actors.stage(S, Some(Stage::Leaving)).await;
    give(
        &actors.host,
        S,
        "after_hold/7",
        &decide(Rule::AfterHold, None),
    )
    .await;
    actors.stage(S, Some(Stage::Unconfirmed)).await;
    actors.stop = watch::channel(false).0;
    actors.run();
    assert!(machine.settled().await.is_empty());
    assert!(machine.asked_to_start().is_empty());
    let after = state(&actors.host, S);
    assert!(after.paused);
    assert_eq!(after.sent.unwrap().stage, Stage::Unconfirmed);
    assert_eq!(after.queue.len(), 1);
    assert_not_in_the_hub(&actors, S, "a");
    actors.end(End::Release).await;
}

/// An earlier attempt with this message ID has no known end, so the admission
/// refuses, and nothing sends the prompt again.
#[tokio::test]
async fn an_uncertain_attempt_of_the_admission_is_not_sent_again() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    hub.add_session_of(PROVIDER, S).await;
    let owner = hub.hub().session_info(S).unwrap().meta.owner_user_id;
    let key = P10ReservationKey {
        owner_user_id: owner.unwrap(),
        operation_id: "a".into(),
        effect_id: "a:attempt:1".into(),
        pool: format!("session:{S}"),
        window_id: "active".into(),
        kind: P10HardKind::Concurrency,
    };
    let earlier = NewP10Reservation {
        owner_user_id: key.owner_user_id.clone(),
        operation_id: key.operation_id.clone(),
        effect_id: key.effect_id.clone(),
        pool: key.pool.clone(),
        window_id: key.window_id.clone(),
        kind: key.kind,
        intent_digest: "d".repeat(64),
        policy_revision: 1,
        pricing_revision: 1,
        lease_epoch: 1,
        limit_amount: 64,
        bound_amount: Some(1),
        admission_id: None,
        now_ms: 1,
    };
    let store = hub.store();
    let held = store.p10_hold_bound(&[P10_SCOPE_GLOBAL], &[P10_CAP_DELIVER], &earlier);
    held.await.unwrap();
    let sent = P10ReservationTransition::MarkDispatched;
    (store.p10_transition_reservation(&key, &sent, 2).await).unwrap();
    begin(&host, S).await;
    let mut request = decided(&host, S, "a").await;
    let prompts = handler(&hub, &host);
    for _ in 0..2 {
        let reply = ask(&prompts, request).await;
        assert_eq!(
            reply.outcome,
            EffectOutcome::NotApplied,
            "{:?}",
            reply.result
        );
        assert_eq!(reply.result[KEEPS_REQUEST], json!(false));
        assert!(machine.asked_to_start().is_empty());
        request = again(&host, S, Origin::Owner).await;
    }
    assert!(machine.settled().await.is_empty());
    hub.end(End::Release).await;
}

/// The owner holds the account while the prompt passes its last checks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_that_comes_during_the_preflight_stops_the_prompt() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    hub.add_session(S).await;
    hold_when_woken(&hub);
    begin(&host, S).await;
    let request = decided(&host, S, "a").await;
    let reply = ask(&handler(&hub, &host), request).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    assert_eq!(reply.result[ACCOUNT_REFUSED], json!(true));
    assert!(machine.settled().await.is_empty());
    assert!(machine.asked_to_start().is_empty(), "a worker was started");
    hub.end(End::Release).await;
}
