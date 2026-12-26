use super::super::lost_prompt::tests::{Restarted, running_labelled};
use super::super::recovery::recover_until_it_waits;
use super::*;
use crate::core::{ABSENT_WORKER_DETAIL, Event, RESTART_DETAIL, Status};
use crate::managed_calls::review::NOTIFY;
use crate::server::RUNTIME_SNAPSHOT_SETTLEMENT_SECONDS;
use serde_json::json;
use std::time::Duration;

const PROVIDERS: [&str; 2] = ["codex", "claude-code"];

fn text(kind: &str, text: &str) -> Event {
    Event::Update {
        update: json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}}),
    }
}

/// The child worked on the prompt when the last Controller stopped. Its Machine
/// has just connected and reported an idle worker.
async fn interrupted(provider: &str, detail: &str) -> Restarted {
    let call = running_labelled(provider, &[(NOTIFY, "parent")]).await;
    let state = &call.fixture.state;
    let (tx, _commands) = tokio::sync::mpsc::unbounded_channel();
    state.machine_control.install(
        call.record.placement.machine_id.clone(),
        "epoch".into(),
        true,
        70,
        tx,
    );
    let hub = &state.hub;
    let cmid = Some("managed-call:call".to_owned());
    hub.push_tagged("child", text("user_message_chunk", "check"), cmid);
    hub.set_status("child", Status::Interrupted, Some(detail.to_owned()));
    call
}

/// What became of the call, how often its parent was told, and how many prompts
/// left for the child.
async fn outcome(call: &mut Restarted) -> (State, Option<String>, usize, usize) {
    let state = &call.fixture.state;
    recover_until_it_waits(state).await;
    let store = state.store.as_ref().unwrap();
    let now = store.managed_call("parent", "call").await.unwrap().unwrap();
    let cmid = crate::store::completion_id_for_call("call");
    let is_notice = |of: Option<&str>| of == Some(cmid.as_str());
    let (queued, _) = state.hub.queue_and_drafts("parent", |_| true).unwrap();
    let told = queued.iter().filter(|row| is_notice(row.cmid.as_deref()));
    let mut told = told.count();
    let mut prompts = 0;
    while let Ok(sent) = call.dispatches.try_recv() {
        told += usize::from(is_notice(sent.cmid.as_deref()));
        prompts += usize::from(sent.session_id == "child");
    }
    (now.state, now.error.map(|error| error.code), told, prompts)
}

fn failed(told: usize) -> (State, Option<String>, usize, usize) {
    (State::Failed, Some("child_crashed".into()), told, 0)
}

#[tokio::test]
async fn a_call_waits_for_the_repeated_end_of_its_childs_turn() {
    for provider in PROVIDERS {
        let mut call = interrupted(provider, RESTART_DETAIL).await;
        for _ in 0..2 {
            assert_eq!(outcome(&mut call).await, (State::Running, None, 0, 0));
        }
        let hub = &call.fixture.state.hub;
        hub.push("child", text("agent_message_chunk", "the result"));
        let end = Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        };
        hub.push("child", end);
        assert_eq!(outcome(&mut call).await, (State::Completed, None, 1, 0));
    }
}

#[tokio::test]
async fn a_call_whose_child_was_cut_off_fails_once_its_machine_had_its_time() {
    for provider in PROVIDERS {
        let mut call = interrupted(provider, RESTART_DETAIL).await;
        let machine = call.record.placement.machine_id.clone();
        let machines = &call.fixture.state.machine_control;
        let settled = Duration::from_secs(RUNTIME_SNAPSHOT_SETTLEMENT_SECONDS);
        machines.age_connection(&machine, settled.saturating_sub(Duration::from_secs(5)));
        assert_eq!(outcome(&mut call).await, (State::Running, None, 0, 0));
        let machines = &call.fixture.state.machine_control;
        machines.age_connection(&machine, Duration::from_secs(5));
        assert_eq!(outcome(&mut call).await, failed(1));
    }
}

#[tokio::test]
async fn any_other_interruption_fails_the_call_at_once() {
    let mut call = interrupted("codex", "current turn stopped by session reload").await;
    assert_eq!(outcome(&mut call).await, failed(1));
}

/// Its Machine came back without the worker of the child, which comes later.
#[tokio::test]
async fn the_parent_of_a_child_without_a_worker_hears_of_it_once() {
    for provider in PROVIDERS {
        let mut call = interrupted(provider, ABSENT_WORKER_DETAIL).await;
        assert_eq!(outcome(&mut call).await, failed(1));
        let hub = call.fixture.state.hub.clone();
        let rows = || {
            let (queue, _) = hub.queue_and_drafts("parent", |_| true).unwrap();
            queue.into_iter().map(|row| row.id).collect::<Vec<_>>()
        };
        let told = rows();
        hub.set_status("child", Status::Busy, None);
        hub.push("child", text("agent_message_chunk", "the result"));
        let end = Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        };
        hub.push("child", end);
        // The same notice still waits, and nothing else was told.
        assert_eq!(outcome(&mut call).await, failed(1));
        assert_eq!((rows(), told.len()), (told, 1));
    }
}
