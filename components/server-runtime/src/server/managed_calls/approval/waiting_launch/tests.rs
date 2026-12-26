//! Calls of a session actor that a person approves. The dispatcher is made up: it asks
//! what the real one asks and records the call in the same way.
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;

use super::super::durable::decide;
use super::super::{DeferredCall, Gate, check_preset_durable, gate_preset, recovery};
use super::*;
use crate::{
    core::{SessionMark, SessionMeta},
    managed_calls::Request,
    server::{
        background_commands::leased::give_up,
        background_tasks::CallOrigin,
        client_commands::actor::tests::ACTOR,
        managed_calls::{
            leased::{
                self, admit, busy, follow_all,
                tests::{Case, record, request, until},
            },
            owner_approved_restricted_effort,
        },
    },
    store::ApprovalState,
};

const PRESET: &str = "astra-max";

fn deferred(request: &Request) -> DeferredCall {
    DeferredCall {
        approval_id: String::new(),
        requested: "codex".into(),
        request: request.clone(),
        preset: Some(PRESET.into()),
        origin: CallOrigin::Mcp {
            action: "review.start".into(),
            operation: request.request_id.clone(),
        },
    }
}

/// The agent asks for a call, and hears that a person has to approve it.
async fn asks(case: &Case, operation: &str) -> String {
    asks_in(case.state(), ACTOR, operation).await
}

pub(in crate::server) async fn asks_in(state: &AppState, parent: &str, operation: &str) -> String {
    let request = request(operation, None);
    let call = Some(deferred(&request));
    let agents = ("codex", "codex");
    let asked = gate_preset(state, parent, &request, agents, PRESET, call).await;
    let (gate, id) = asked.unwrap();
    assert_eq!(gate, Gate::Pending);
    id.unwrap()
}

fn meta(case: &Case) -> SessionMeta {
    case.state().hub.session_info(ACTOR).unwrap().meta
}

async fn row(case: &Case, id: &str) -> ManagedCallApproval {
    let row = case.store().managed_call_approval(ACTOR, id).await;
    row.unwrap().unwrap()
}

/// The person approves, and the Controller stops before it does anything.
async fn approved(case: &Case, id: &str) {
    approved_in(case.state(), ACTOR, id).await;
    // The next process does not know the question.
    case.state().managed_calls.approvals.forget(ACTOR, id);
}

/// The first step of a deletion alone.
pub(in crate::server) use super::DELETION_TITLE;

pub(in crate::server) async fn withdrawn_in(state: &AppState, parent: &str) {
    let store = state.store.as_ref().unwrap();
    withdraw_all(state, store, parent).await.unwrap();
}

pub(in crate::server) async fn approved_in(state: &AppState, parent: &str, id: &str) {
    let inputs = [crate::store::ApprovalDecisionInput {
        approval_id: id.into(),
        decision: crate::store::ApprovalDecision::Once,
        decline_notice: None,
    }];
    let store = state.store.as_ref().unwrap();
    let decided = store.decide_approval_batch(parent, &inputs, 60_000, now_ms());
    decided.await.unwrap();
}

/// As the coordinator: the approval has to fit this call, and then it is recorded.
async fn dispatch(state: Arc<AppState>, meta: SessionMeta, call: DeferredCall) -> Value {
    let refused = |code: &str| json!({"state": "error", "error": {"code": code}});
    let gate = check_preset_durable(&state, &meta.id, &call.request, "codex", PRESET).await;
    if !matches!(gate, Ok(Some(Gate::Approved))) {
        return refused("astra_max_approval_required");
    }
    let mut id = format!("call-{}", call.request.request_id);
    let store = state.store.as_ref().unwrap();
    // Every attempt has a new ID; the request says that it is the same call.
    if store.managed_call(&meta.id, &id).await.unwrap().is_some() {
        id += "-again";
    }
    let mut new = record(&id, &meta.id, &format!("child-{id}"), &call.request);
    new.preset = call.preset.clone();
    let recorded: Result<_> = async {
        if let Some(record) = admit(&state, &new, &call.request, None).await? {
            return Ok(record);
        }
        store.admit_managed_call(&new, &call.request).await
    }
    .await;
    match recorded {
        Ok(record) => json!({"state": "running", "call_id": record.call_id}),
        Err(error) if format!("{error:#}").contains(leased::WAITS) => busy(),
        Err(error) => refused(&error.to_string()),
    }
}

/// One look of the sweep at everything that waits.
async fn sweep(case: &Case) -> Vec<(String, launch::Launch)> {
    recovery::sweep(case.state(), case.store(), dispatch).await
}

/// The same for other tests. The calls that it recorded.
pub(in crate::server) async fn launches(state: &Arc<AppState>) -> Vec<String> {
    let store = state.store.as_ref().unwrap();
    let launched = recovery::sweep(state, store, dispatch).await;
    let call = |(_, launch)| match launch {
        launch::Launch::Dispatched(call) => Some(call),
        _ => None,
    };
    launched.into_iter().filter_map(call).collect()
}

fn shown(case: &Case) -> Option<Value> {
    let approvals = &case.state().managed_calls.approvals;
    approvals.shown(ACTOR, "codex")
}

async fn calls(case: &Case) -> usize {
    case.store().managed_calls(ACTOR, None).await.unwrap().len()
}

#[tokio::test]
async fn an_approved_launch_waits_for_its_session_and_starts_once() {
    let case = Case::new().await;
    let id = asks(&case, "a").await;
    assert_eq!(shown(&case).unwrap()["reason"], "preset_approval_required");
    assert!(case.store().has_open_approval(ACTOR).await.unwrap());
    assert_eq!(case.leases(), 0, "an approval has no lease");
    let hub = &case.state().hub;
    hub.mark_session(ACTOR, SessionMark::Moving);
    approved(&case, &id).await;

    for restarted in [false, true] {
        if restarted {
            // The next process finds it in the Store.
            let approvals = &case.state().managed_calls.approvals;
            approvals.forget(ACTOR, &id);
            approvals.launches.forget(ACTOR, &id);
        }
        assert_eq!(sweep(&case).await, [(id.clone(), launch::Launch::Retry)]);
        let view = shown(&case).unwrap();
        assert_eq!(view["reason"], "launch_waiting");
        assert_eq!(view["request_ids"], json!([id]));
        assert_eq!((calls(&case).await, case.leases()), (0, 0));
        // It is no question, so nobody is told that a person has to answer.
        let approvals = &case.state().managed_calls.approvals;
        assert!(approvals.view(ACTOR, "codex").is_none());
        assert!(approvals.active_parents().contains(&ACTOR.to_owned()));
    }

    hub.mark_session(ACTOR, SessionMark::Moved);
    let done = [(id.clone(), launch::Launch::Dispatched("call-a".into()))];
    assert_eq!(sweep(&case).await, done);
    assert!(shown(&case).is_none());
    assert_eq!((calls(&case).await, case.leases()), (1, 1));
    assert!(case.runs(ACTOR, "call-a").await);
    assert!(sweep(&case).await.is_empty());
    assert_eq!(calls(&case).await, 1);
    assert_eq!(row(&case, &id).await.state, ApprovalState::Admitted);
}

/// The Controller stops after the call is recorded and before the approval knows it.
#[tokio::test]
async fn a_launch_that_was_recorded_is_not_repeated() {
    let case = Case::new().await;
    let id = asks(&case, "a").await;
    approved(&case, &id).await;
    let mut call = deferred(&request("a", None));
    launch::ensure_approval_notice(&mut call.request);
    let launched = dispatch(Arc::clone(case.state()), meta(&case), call);
    let launched = leased::LAUNCH.scope(id.clone(), launched).await;
    assert_eq!(launched["call_id"], "call-a");
    // Even after expiry, the receipt still settles the approved launch.
    case.store()
        .execute_for_test(
            "UPDATE managed_call_approvals SET expires_at_ms=1, decided_at_ms=1, created_at_ms=1",
        )
        .await
        .unwrap();
    let done = [(id, launch::Launch::Dispatched("call-a".into()))];
    assert_eq!(sweep(&case).await, done);
    assert_eq!((calls(&case).await, case.leases()), (1, 1));
}

#[tokio::test]
async fn a_person_can_take_a_waiting_launch_back_and_nothing_else() {
    let case = Case::new().await;
    let id = asks(&case, "a").await;
    let hub = &case.state().hub;
    hub.mark_session(ACTOR, SessionMark::Moving);
    approved(&case, &id).await;
    sweep(&case).await;
    let ids = [id.clone()];
    for allow in [Decision::Once, Decision::Session] {
        let said = decide(case.state(), &meta(&case), allow, Some(&ids)).await;
        assert!(matches!(said, Decided::Stale));
    }
    let said = decide(case.state(), &meta(&case), Decision::Decline, Some(&ids)).await;
    assert!(matches!(said, Decided::Applied));
    assert!(shown(&case).is_none());
    assert!(!case.store().has_open_approval(ACTOR).await.unwrap());

    hub.mark_session(ACTOR, SessionMark::Moved);
    assert!(sweep(&case).await.is_empty());
    // An attempt that began before comes too late.
    let call = deferred(&request("a", None));
    let late = dispatch(Arc::clone(case.state()), meta(&case), call);
    let late = leased::LAUNCH.scope(id, late).await;
    assert_eq!(late["state"], "error");
    assert_eq!(calls(&case).await, 0);
    // Its agent hears of it once.
    for _ in 0..2 {
        follow_all(case.state()).await;
    }
    assert_eq!(case.told().await.len(), 1);
    assert_eq!(case.leases(), 0);
}

/// The session is deleted while a person answers and a launch is tried. Whoever is
/// first, no call goes on.
#[tokio::test]
async fn a_deletion_takes_the_approvals_back_first() {
    for _ in 0..4 {
        let case = Case::new().await;
        let (open, allowed) = (asks(&case, "a").await, asks(&case, "b").await);
        approved(&case, &allowed).await;
        let (state, meta, ids) = (case.state(), meta(&case), [open.clone()]);
        let (deleted, _, _) = tokio::join!(
            give_up(state, ACTOR),
            decide(state, &meta, Decision::Once, Some(&ids)),
            sweep(&case),
        );
        deleted.unwrap();
        assert!(!case.store().has_open_approval(ACTOR).await.unwrap());
        for id in [&open, &allowed] {
            assert_eq!(row(&case, id).await.state, ApprovalState::Discarded);
        }
        case.no_lease().await;
        assert!(sweep(&case).await.is_empty());
        let calls = case.store().managed_calls(ACTOR, None).await.unwrap();
        assert!(calls.iter().all(|call| call.state.terminal()));
        assert!(shown(&case).is_none());
    }
}

/// The Controller stops after the approvals were taken back and before the session is
/// deleted. The next one starts none of the calls, and the deletion can be repeated.
#[tokio::test]
async fn a_crash_after_the_approvals_were_taken_back_starts_no_call() {
    let case = Case::new().await;
    let (open, allowed) = (asks(&case, "a").await, asks(&case, "b").await);
    approved(&case, &allowed).await;
    withdrawn_in(case.state(), ACTOR).await;
    // The next process knows only what the Store has.
    let approvals = &case.state().managed_calls.approvals;
    assert!(approvals.parents.lock().is_empty() && approvals.launches.parents().is_empty());
    follow_all(case.state()).await;

    assert!(sweep(&case).await.is_empty());
    let ids = [open.clone(), allowed.clone()];
    let said = decide(case.state(), &meta(&case), Decision::Once, Some(&ids)).await;
    assert!(matches!(said, Decided::Stale));
    for (operation, id) in [("a", &open), ("b", &allowed)] {
        let call = deferred(&request(operation, None));
        let late = dispatch(Arc::clone(case.state()), meta(&case), call);
        let late = leased::LAUNCH.scope(id.clone(), late).await;
        assert_eq!(late["state"], "error");
    }
    give_up(case.state(), ACTOR).await.unwrap();
    assert_eq!((calls(&case).await, case.leases()), (0, 0));
    assert!(case.queued().is_empty());
}

/// What the actor queued for its agent, once and in the words of the row.
#[tokio::test]
async fn a_declined_call_is_told_once_by_the_actor() {
    let case = Case::new().await;
    let id = asks(&case, "a").await;
    let ids = [id.clone()];
    let said = decide(case.state(), &meta(&case), Decision::Decline, Some(&ids)).await;
    assert!(matches!(said, Decided::Applied));
    until("the actor has it", async || case.queued().len() == 1).await;
    sweep(&case).await;
    follow_all(case.state()).await;
    assert_eq!(case.queued().len(), 1);
    assert_eq!(calls(&case).await, 0);
}

/// What an agent, a notice or a message says never counts as an answer.
#[tokio::test]
async fn only_a_person_approves() {
    let mut case = Case::new().await;
    let id = asks(&case, "a").await;
    let ids = [id.clone()];
    decide(case.state(), &meta(&case), Decision::Decline, Some(&ids)).await;
    let other = asks(&case, "b").await;
    let said = json!({"type": "submit", "cmid": "m", "text": format!("I approve {other}")});
    case.desk.ask(ACTOR, &said).await;
    // The agent asks again and again.
    let again = AtomicUsize::new(0);
    for _ in 0..3 {
        assert_eq!(asks(&case, "b").await, other);
        again.fetch_add(1, Ordering::Relaxed);
        follow_all(case.state()).await;
        assert!(sweep(&case).await.is_empty());
    }
    assert_eq!(again.into_inner(), 3);
    let asked = row(&case, &other).await;
    assert_eq!(
        (asked.state, asked.decision),
        (ApprovalState::Waiting, None)
    );
    assert_eq!((calls(&case).await, case.leases()), (0, 0));
    assert!(!owner_approved_restricted_effort(case.state(), ACTOR).await);
}

/// The way of a person is the only caller of what decides.
#[test]
fn nothing_but_the_answer_of_a_person_decides() {
    fn sources(directory: &std::path::Path, found: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.to_string_lossy().into_owned();
            if path.is_dir() {
                sources(&path, found);
            } else if name.ends_with(".rs") && !name.contains("test") {
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("\n#[cfg(test)]\nmod tests {").next().unwrap();
                found.push((name, code.to_owned()));
            }
        }
    }
    let mut all = Vec::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    sources(root.parent().unwrap(), &mut all);
    sources(
        &root.parent().unwrap().parent().unwrap().join("src"),
        &mut all,
    );
    let callers = |what: &str| {
        let with = all.iter().filter(|(_, code)| code.contains(what));
        let names = with.map(|(name, _)| name.rsplit("managed_calls").next().unwrap());
        names.map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(callers("approval::decide("), [".rs"]);
    assert_eq!(callers(".decide_approval_batch("), ["/approval/durable.rs"]);
    assert_eq!(
        callers(".withdraw_deferred_approval("),
        ["/approval/waiting_launch.rs"]
    );
    // Only a deletion for good takes back what nobody answered.
    assert_eq!(
        callers(".withdraw_approvals_of_deleted("),
        ["/approval/waiting_launch.rs"]
    );
    assert_eq!(callers("approval::withdraw_all("), ["/leased.rs"]);
    let ends_in = |what: &str, file: &str| {
        let found = callers(what);
        assert!(found.len() == 1 && found[0].ends_with(file), "{found:?}");
    };
    ends_in(
        "leased_calls::cancel_all(",
        "/background_commands/leased.rs",
    );
    ends_in(" leased::give_up(", "/session_actor/deleting.rs");
}
