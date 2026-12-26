use super::super::observe;
use super::*;
use crate::managed_calls::Request;
use crate::managed_calls::lifecycle::{Placement, State};
use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};
use crate::remote_runtime::RemoteRuntime;
use crate::server::capability_exposure::test_support::Fixture;
use crate::server::peer_notices::tests::{attach_store_hub, fixture, worker};
use serde_json::json;
use tokio::sync::{mpsc, watch};

const CMID: &str = "managed-call:call";

pub(in crate::server::managed_calls) struct Restarted {
    pub fixture: Fixture,
    pub record: Record,
    pub dispatches: mpsc::Receiver<crate::core::DispatchReq>,
    _stop: watch::Sender<bool>,
}

/// A Controller that finds a running call. The one before recorded its prompt
/// as handed over, and nothing shows that it arrived.
async fn restarted() -> Restarted {
    let running = running().await;
    running.handed_over().await;
    running
}

/// The same before its prompt was handed over.
pub(in crate::server::managed_calls) async fn running() -> Restarted {
    running_with("codex").await
}

pub(in crate::server::managed_calls) async fn running_with(child: &str) -> Restarted {
    running_labelled(child, &[]).await
}

/// The same with a call that has these labels too.
pub(in crate::server::managed_calls) async fn running_labelled(
    child: &str,
    labels: &[(&str, &str)],
) -> Restarted {
    let mut fixture = fixture().await;
    fixture.add("parent", "codex", false).await;
    fixture.add("child", child, false).await;
    let (stop, _writer) = attach_store_hub(&mut fixture);
    let hub = &fixture.state.hub;
    let (tx, dispatches) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    hub.set_status("child", crate::core::Status::Exited, None);
    let store = fixture.state.store.as_ref().unwrap();
    let record = running_call(store, labels).await;
    Restarted {
        fixture,
        record,
        dispatches,
        _stop: stop,
    }
}

async fn running_call(store: &Store, labels: &[(&str, &str)]) -> Record {
    let request = json!({"schema": 1, "request_id": "request", "purpose": "analysis",
        "instruction": "check", "context": {"scope": "current-worktree"},
        "access": "read-only", "conversation": {"mode": "fresh"}});
    let mut request = Request::parse(request.to_string().as_bytes()).unwrap();
    let labels = labels.iter().map(|(of, is)| ((*of).into(), (*is).into()));
    request.labels.extend(labels);
    let queued = Record {
        schema: 1,
        call_id: "call".into(),
        request_id: "request".into(),
        request_digest: request.digest(),
        provider: "codex".into(),
        purpose: request.purpose,
        access: request.access,
        labels: request.labels.clone(),
        placement: Placement {
            service_id: "capability-test".into(),
            parent_session_id: "parent".into(),
            parent_revision: "r1".into(),
            machine_id: "hawk".into(),
            workspace_id: "project".into(),
            cwd: "/tasks/project".into(),
        },
        child_session_id: "child".into(),
        state: State::Queued,
        revision: 1,
        created_at_ms: 1_000,
        updated_at_ms: 1_000,
        started_at_ms: None,
        finished_at_ms: None,
        preset: None,
        selection: None,
        configuration: None,
        provider_account_id: None,
        input_revision: None,
        result: None,
        runtime_machine_id: None,
        provider_version: None,
        provider_generation_digest: None,
        child_cursor: None,
        input_files: Vec::new(),
        cancel_requested_at_ms: None,
        error: None,
    };
    store.admit_managed_call(&queued, &request).await.unwrap();
    let mut starting = queued.clone();
    starting.state = State::Starting;
    starting.revision = 2;
    let mut running = starting.clone();
    running.state = State::Running;
    running.revision = 3;
    running.started_at_ms = Some(1_002);
    running.updated_at_ms = 1_002;
    running.child_cursor = Some(0);
    running.input_revision = Some(queued.request_digest.clone());
    let steps = [starting, running.clone()];
    let advanced = store.advance_managed_call_through(&queued, &steps).await;
    assert!(advanced.unwrap());
    running
}

/// Long after the restart: what its Machine shows by now is all there is.
pub(in super::super) fn late() -> Follow {
    let ago = |by| Instant::now().checked_sub(by).unwrap();
    Follow {
        since: ago(RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT),
        missing: Some(ago(LOOK_AGAIN)),
        unreadable: false,
    }
}

impl Restarted {
    async fn handed_over(&self) {
        let origin = DeliveryOrigin::cowboy("managed_call");
        let dispatch = PromptDispatchRecord {
            session_id: "child".into(),
            cmid: CMID.into(),
            origin: origin.clone(),
            trigger: origin,
            dispatched_at_ms: 1_003,
            undelivered_retired: false,
            dispatch_seq: 0,
        };
        let state = &self.fixture.state;
        let store = state.store.as_ref().unwrap();
        store.record_prompt_dispatch(&dispatch).await.unwrap();
        state.hub.hydrate_prompt_dispatches(vec![dispatch]);
    }

    /// Follow the call once, and say what became of it.
    pub(in super::super) async fn look(&mut self, mut follow: Follow) -> (State, Option<String>) {
        let state = &self.fixture.state;
        let store = state.store.as_ref().unwrap();
        observe(state, store, &self.record, &mut follow).await;
        assert!(self.dispatches.try_recv().is_err(), "nothing is sent");
        let call = store.managed_call("parent", "call").await.unwrap().unwrap();
        (call.state, call.error.map(|error| error.code))
    }

    fn unconfirmed() -> (State, Option<String>) {
        (State::Failed, Some("prompt_unconfirmed".into()))
    }

    fn open() -> (State, Option<String>) {
        (State::Running, None)
    }
}

#[tokio::test]
async fn a_prompt_that_nobody_can_have_ends_its_call_and_is_not_sent_again() {
    let mut call = restarted().await;
    assert_eq!(call.look(late()).await, Restarted::unconfirmed());
}

#[tokio::test]
async fn a_call_waits_while_its_worker_may_still_show_the_prompt() {
    let mut call = restarted().await;
    // Its Machine may still come back.
    let early = Follow {
        since: Instant::now(),
        ..late()
    };
    assert_eq!(call.look(early).await, Restarted::open());
    // Its worker has a prompt.
    let state = &call.fixture.state;
    let mut busy = worker("child", "running");
    busy.pending_prompt_count = 1;
    let runtime = RemoteRuntime::for_test(state.hub.clone(), vec![busy]);
    runtime.connect_for_test();
    state.runtime_router.install("hawk".into(), runtime);
    assert_eq!(call.look(late()).await, Restarted::open());
}

#[tokio::test]
async fn a_call_waits_while_the_transcript_of_its_child_cannot_be_read() {
    let mut call = restarted().await;
    let store = call.fixture.state.store.clone().unwrap();
    store.hide_transcript("child", true).await.unwrap();
    assert_eq!(call.look(late()).await, Restarted::open());
    store.hide_transcript("child", false).await.unwrap();
    assert_eq!(call.look(late()).await, Restarted::unconfirmed());
}
