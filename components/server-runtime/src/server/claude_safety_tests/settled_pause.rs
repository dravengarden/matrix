//! The pause of a session that a person settled, in the Hub. What Matrix sends by
//! itself waits for a person as well: a timer, a notice, the superagent and whoever
//! sends past the queue. In each case nothing but the pause is in the way.
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};

use super::hub::HubController;
use super::machine::Machine;
use super::moved_session::{PROVIDER, owner};
use super::released_hold::idle;
use super::{Controller as _, End};
use crate::acp::AgentCommand;
use crate::core::settings_keys::{SESSION_PAUSE_REASON_PREFIX, SESSION_QUEUE_PAUSED_PREFIX};
use crate::core::{Inbound, PAUSE_NEEDS_A_PERSON, QueuedMessage, Status};
use crate::model::{Delivery, PAUSE_MAY_HAVE_BEEN_SENT};
use crate::prompt_origin::RequestCaller;
use crate::runtime_wire::SubagentLaunchPolicy;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::managed_calls::complete_and_notify;

use crate::server::client_commands::{refuse_command, settled_pause};
use crate::server::client_ws;
use crate::server::workflows::spawn::dispatch_agent_turn;
use crate::store::fixtures::{workflow, workflow_agent};
use crate::store::workflows::{AdmitWorkflowAgentOutcome, WorkflowRpcKind};
use crate::superagent::{DispatchContext, PROMPT_PREFIX};

const CLAUDE: &str = "claude-code";
/// Its worker sleeps.
const ASLEEP: &str = "asleep";
/// Its worker is idle: a person has sent one prompt past the pause.
const RUNS: &str = "runs";

/// Settled sessions with an empty queue, as they are after the next start.
async fn settled(dir: &Path, machine: &Machine, sessions: &[&str]) -> HubController {
    settled_of(CLAUDE, dir, machine, sessions).await
}

async fn settled_of(
    provider: &str,
    dir: &Path,
    machine: &Machine,
    sessions: &[&str],
) -> HubController {
    let controller = HubController::start(dir, machine).await;
    let hub = controller.hub();
    for session in sessions {
        if provider == CLAUDE {
            controller.add_session(session).await;
        } else {
            controller.add_session_of(provider, session).await;
        }
        let put = |prefix: &str, value: Value| hub.set_setting(format!("{prefix}{session}"), value);
        put(SESSION_QUEUE_PAUSED_PREFIX, json!(true));
        put(SESSION_PAUSE_REASON_PREFIX, json!(PAUSE_MAY_HAVE_BEEN_SENT));
    }
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
    controller.end(End::Release).await;
    let controller = HubController::start(dir, machine).await;
    for session in sessions {
        let hub = controller.hub();
        assert!(hub.waits_for_person(session), "{session}");
        assert!(hub.ensure_resident(session, "test").await.unwrap());
        assert!(hub.waits_for_person(session), "{session}");
    }
    controller
}

async fn idle_and_asleep(dir: &Path, machine: &Machine) -> HubController {
    idle_and_asleep_of(CLAUDE, dir, machine).await
}

async fn idle_and_asleep_of(provider: &str, dir: &Path, machine: &Machine) -> HubController {
    let controller = settled_of(provider, dir, machine, &[ASLEEP, RUNS]).await;
    person_sends(&controller, machine, RUNS, 1).await;
    assert!(controller.hub().waits_for_person(RUNS));
    controller
}

/// Past the pause, which stays. Its turn is the `count`th and ends.
async fn person_sends(controller: &HubController, machine: &Machine, session: &str, count: usize) {
    let (id, person) = (format!("go-{count}"), RequestCaller::Person);
    let (hub, cmid) = (controller.hub(), Some(id.clone()));
    hub.force_submit_admission(session, id.clone(), vec![], cmid, false, &person);
    ends(controller, machine, session, (count, &id)).await;
}

/// This prompt left as the last one, and its turn ends.
async fn ends(controller: &HubController, machine: &Machine, session: &str, last: (usize, &str)) {
    assert!(
        machine.wait_for(last.0).await,
        "{}",
        controller.explain().await
    );
    let sent = machine.settled().await;
    let newest = sent.last().unwrap();
    assert_eq!((sent.len(), newest.id.as_str()), last);
    assert_eq!(newest.session, session);
    machine.echo(session, last.1, &newest.text);
    machine.finish(session);
    idle(controller, session).await;
}

fn queue(controller: &HubController, session: &str) -> Vec<QueuedMessage> {
    let (queue, _) = controller
        .hub()
        .queue_and_drafts(session, |_| true)
        .unwrap();
    queue
}

/// The queue once everything of it is stored: rows are shown only then.
async fn stored_queue(controller: &HubController, session: &str) -> Vec<QueuedMessage> {
    let stored = controller.hub().store_barrier().unwrap();
    assert!(stored.await.unwrap().unwrap());
    queue(controller, session)
}

/// Everything that lets a queue go on by itself.
fn goes_on(controller: &HubController, session: &str, id: &str) {
    let hub = controller.hub();
    assert!(!hub.wake_queued_call_notice(session, id));
    hub.set_paused(session, false);
    hub.drain_now(session, &RequestCaller::Automation);
    hub.retry_explicit_wait(session);
    hub.retry_connected_head(session, None);
    hub.retry_resource_wait(session);
    hub.context_state_changed(session);
}

/// Both sessions got one prompt of this kind. It waits, and leaves once when a
/// person resumes.
async fn waits_for_a_person(controller: &HubController, machine: &Machine, kind: &str) {
    let before = machine.settled().await.len();
    let mut ids = Vec::new();
    for session in [ASLEEP, RUNS] {
        for _ in 0..500 {
            if !queue(controller, session).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let rows = queue(controller, session);
        assert_eq!(rows.len(), 1, "{session}: {}", controller.explain().await);
        let id = rows[0].cmid.clone().unwrap();
        assert!(id.starts_with(kind), "{id}");
        goes_on(controller, session, &id);
        ids.push((session, id));
    }
    assert_eq!(machine.settled().await.len(), before, "{kind}");
    let launches = machine.launches();
    for (n, (session, id)) in ids.iter().enumerate() {
        assert_eq!(queue(controller, session).len(), 1, "{kind}, {session}");
        let hub = controller.hub();
        hub.resume_for_person(session);
        if *session == ASLEEP {
            // A resume wakes nobody.
            hub.drain_now(session, &RequestCaller::Person);
        }
        ends(controller, machine, session, (before + n + 1, id)).await;
    }
    assert!(
        machine.launches() <= launches + 1,
        "only the one that slept"
    );
}

#[tokio::test]
async fn a_wakeup_of_a_settled_session_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    // Claude gets no wakeup of Matrix.
    let controller = idle_and_asleep_of(PROVIDER, directory.path(), &machine).await;
    for session in [ASLEEP, RUNS] {
        let due = Utc::now().timestamp_millis() + 200;
        let hub = controller.hub();
        hub.schedule_wakeup_at(session, due, "wakeup".into());
    }
    waits_for_a_person(&controller, &machine, "__wake__").await;
    controller.end(End::Release).await;
}

#[tokio::test]
async fn a_scheduled_draft_of_a_settled_session_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = idle_and_asleep(directory.path(), &machine).await;
    for session in [ASLEEP, RUNS] {
        let due = Utc::now().timestamp_millis() + 200;
        let (text, person) = ("later".to_owned(), RequestCaller::Person);
        let (hub, front) = (controller.hub(), Delivery::Front);
        hub.schedule_draft(session, None, None, text, vec![], due, front, &person);
    }
    waits_for_a_person(&controller, &machine, "__sched__").await;
    controller.end(End::Release).await;
}

#[tokio::test]
async fn a_notice_to_a_settled_session_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = idle_and_asleep(directory.path(), &machine).await;
    for session in [ASLEEP, RUNS] {
        let (hub, store) = (controller.hub(), controller.store());
        complete_and_notify(&hub, &store, session, &format!("of-{session}")).await;
    }
    waits_for_a_person(&controller, &machine, "call-notice:").await;
    controller.end(End::Release).await;
}

/// Neither one of the pair may be paused like that, and nothing is kept for later.
#[tokio::test]
async fn the_superagent_does_not_reach_a_settled_session() {
    const BOSS: &str = "boss";
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = idle_and_asleep(directory.path(), &machine).await;
    let hub = controller.hub();
    controller.add_session(BOSS).await;
    person_sends(&controller, &machine, BOSS, 2).await;
    let asks = |to: &str, id: &str| {
        let supervision = DispatchContext {
            owner: OWNER_ID.into(),
            coordinator: BOSS.into(),
            worker: RUNS.into(),
            revision: 1,
            evidence: "e".into(),
            follow_up: to == RUNS,
        };
        assert_eq!(supervision.target(), to);
        let cmid = format!("{PROMPT_PREFIX}{id}");
        hub.dispatch_superagent_once(to, "look".into(), cmid, supervision)
    };
    assert!(!asks(RUNS, "1") && !asks(BOSS, "2"));
    assert_eq!(machine.settled().await.len(), 2);
    for session in [RUNS, BOSS] {
        assert!(queue(&controller, session).is_empty());
        assert!(!hub.session_has_in_flight_prompt(session));
    }
    hub.resume_for_person(RUNS);
    assert!(asks(RUNS, "3"), "nothing but the pause was in the way");
    controller.end(End::Release).await;
}

fn prompt(id: &str) -> AgentCommand {
    AgentCommand::Prompt(vec![id.to_owned().into()], Some(id.into()), None)
}

/// Whoever sends without the queue meets the pause at the Supervisor. What a
/// person sends goes on, because the queue has let it go.
#[tokio::test]
async fn nothing_goes_to_the_worker_of_a_settled_session_without_its_queue() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = idle_and_asleep(directory.path(), &machine).await;
    let supervisor = &controller.state().supervisor;
    let launches = machine.launches();
    for session in [ASLEEP, RUNS] {
        let refused = supervisor.send(session, prompt("past")).unwrap_err();
        assert_eq!(refused, PAUSE_NEEDS_A_PERSON, "{session}");
        // Other commands do not concern the pause.
        supervisor.send(session, AgentCommand::Cancel).unwrap();
    }
    assert_eq!(machine.settled().await.len(), 1);
    assert_eq!(machine.launches(), launches);
    person_sends(&controller, &machine, ASLEEP, 2).await;
    person_sends(&controller, &machine, RUNS, 3).await;
    controller.hub().resume_for_person(RUNS);
    supervisor.send(RUNS, prompt("direct")).unwrap();
    assert!(machine.wait_for(4).await, "{}", controller.explain().await);
    controller.end(End::Release).await;
}

/// The step says why, and nobody sends it again.
#[tokio::test]
async fn a_follow_up_of_a_workflow_fails_at_a_settled_session() {
    const CHILD: &str = "child-a";
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = settled(directory.path(), &machine, &["parent", CHILD]).await;
    let (state, store) = (controller.state(), controller.store());
    let at_ms = Utc::now().timestamp_millis();
    let mut new = workflow("w", "parent", at_ms);
    new.owner_user_id = OWNER_ID.into();
    new.deadline_ms = at_ms + 3_600_000;
    store.admit_workflow(new.clone()).await.unwrap();
    let runs = store.mark_workflow_running("w", &new.run_incarnation, at_ms);
    assert!(runs.await.unwrap().is_some());
    let kind = WorkflowRpcKind::AgentRun;
    let reserved = store.check_or_reserve_workflow_rpc("w", "ask", kind, "h", at_ms);
    reserved.await.unwrap();
    let mut agent = workflow_agent("a", &new, "ask", at_ms);
    agent.owner_user_id = OWNER_ID.into();
    let agent = store.admit_workflow_agent_run(agent).await.unwrap();
    let AdmitWorkflowAgentOutcome::Admitted(agent) = agent else {
        panic!("{agent:?}")
    };
    assert_eq!(agent.session_id, CHILD);
    let step = dispatch_agent_turn(state, &store, &agent, "look again", None);
    let failed = step.await.unwrap_err();
    assert_eq!(failed.code, "dispatch_failed");
    assert_eq!(failed.message, PAUSE_NEEDS_A_PERSON);
    // Longer than two rounds of what looks after workflows.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(machine.settled().await.is_empty());
    assert_eq!(machine.launches(), 0);
    assert!(queue(&controller, CHILD).is_empty());
    controller.end(End::Release).await;
}

/// Nobody but a person can end this pause, so a child session lets them resume it
/// and remove what waits, and takes nothing else.
#[tokio::test]
async fn a_person_resumes_a_settled_child_and_nothing_more() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = settled(directory.path(), &machine, &[ASLEEP]).await;
    // It is there, so only the child is in the way of a move.
    controller.add_session("other").await;
    let hub = controller.hub();
    let policy = SubagentLaunchPolicy {
        parent_session_id: "parent".into(),
        enable_write_tools: false,
        enable_mcp_tools: false,
    };
    hub.set_subagent_identity(ASLEEP, "parent".into(), policy);
    assert!(hub.is_orchestrated_child(ASLEEP));
    let ask = async |caller: RequestCaller, mut command: Value| {
        command["session_id"] = json!(ASLEEP);
        let (who, mut held) = (owner(), std::collections::HashMap::new());
        let (state, text) = (Arc::clone(controller.state()), command.to_string());
        client_ws::handle_command(&state, &who, &caller, &text, &mut held, None).await
    };
    let resume = || json!({"type": "set_paused", "paused": false});
    for caller in [RequestCaller::agent("parent"), RequestCaller::Automation] {
        assert!(!ask(caller.clone(), resume()).await, "{caller:?}");
        // Already the first check says no, and not only the next one.
        let mut named = resume();
        named["session_id"] = json!(ASLEEP);
        let named = serde_json::from_value(named).unwrap();
        let ends = settled_pause::settles_by_person(controller.state(), &caller, &named);
        assert!(!ends, "{caller:?}");
    }
    let others = [
        json!({"type": "set_paused", "paused": true}),
        json!({"type": "submit", "text": "past", "cmid": "c-1", "force": true}),
        json!({"type": "submit", "text": "past", "cmid": "c-2"}),
        json!({"type": "retry_turn"}),
        json!({"type": "clear_queue"}),
        json!({"type": "add_draft", "text": "a draft", "cmid": "c-3"}),
        json!({"type": "edit_queued", "id": "q-1", "text": "another"}),
        json!({"type": "queued_to_draft", "id": "q-1"}),
        json!({"type": "reorder_queue", "order": ["q-1"]}),
        json!({"type": "reorder_drafts", "order": ["d-1"]}),
        json!({"type": "move_draft", "id": "d-1", "to_session": "other"}),
    ];
    for command in &others {
        let done = ask(RequestCaller::Person, command.clone()).await;
        assert!(!done, "{command}");
    }
    assert!(hub.waits_for_person(ASLEEP));
    controller.submit(ASLEEP, "w-1", "may have been sent").await;
    let waits = stored_queue(&controller, ASLEEP).await;
    assert_eq!(waits.len(), 1);
    let remove = || json!({"type": "remove_queued", "id": waits[0].id});
    for caller in [RequestCaller::agent("parent"), RequestCaller::Automation] {
        assert!(!ask(caller, remove()).await);
        assert_eq!(stored_queue(&controller, ASLEEP).await.len(), 1);
    }
    assert!(ask(RequestCaller::Person, remove()).await);
    assert!(stored_queue(&controller, ASLEEP).await.is_empty());
    // That sent nothing, and the pause stays.
    assert!(machine.settled().await.is_empty());
    assert!(hub.waits_for_person(ASLEEP));
    // Nor does a draft of another session get in.
    let mut inside = json!({"type": "move_draft", "id": "d-1", "to_session": ASLEEP});
    inside["session_id"] = json!("other");
    let inside: Inbound = serde_json::from_value(inside).unwrap();
    let (state, sid) = (controller.state(), Some("other".to_owned()));
    let caller = RequestCaller::Person;
    assert!(refuse_command(
        state,
        &owner(),
        &caller,
        &inside,
        &sid,
        &None
    ));
    assert!(ask(RequestCaller::Person, resume()).await);
    let paused = || hub.session_info(ASLEEP).unwrap().meta.paused;
    assert!(!hub.waits_for_person(ASLEEP) && !paused());
    // An ordinary pause of a child is still not for them.
    hub.set_paused(ASLEEP, true);
    assert!(!ask(RequestCaller::Person, resume()).await);
    assert!(!ask(RequestCaller::Person, remove()).await);
    assert!(paused());
    assert!(machine.settled().await.is_empty());
    assert_eq!(hub.status(ASLEEP), Some(Status::Exited));
    controller.end(End::Release).await;
}

/// Its runner would put the prompt back, so nobody removes it from the queue. The
/// person stops the call instead.
#[tokio::test]
async fn the_prompt_of_a_call_is_not_removed_from_a_settled_child() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = settled(directory.path(), &machine, &[ASLEEP]).await;
    let hub = controller.hub();
    let _ = hub.submit_managed_prompt(ASLEEP, "call", "look at it".into());
    let waits = stored_queue(&controller, ASLEEP).await;
    assert_eq!(waits.len(), 1);
    let remove = json!({"type": "remove_queued", "session_id": ASLEEP, "id": waits[0].id});
    for caller in [RequestCaller::agent("parent"), RequestCaller::Person] {
        let (who, mut held) = (owner(), std::collections::HashMap::new());
        let (state, text) = (Arc::clone(controller.state()), remove.to_string());
        assert!(!client_ws::handle_command(&state, &who, &caller, &text, &mut held, None).await);
        assert_eq!(
            stored_queue(&controller, ASLEEP).await.len(),
            1,
            "{caller:?}"
        );
    }
    // This is what the stop of a call does with its prompt.
    assert!(hub.discard_managed_prompt(ASLEEP, "call"));
    assert!(stored_queue(&controller, ASLEEP).await.is_empty());
    assert!(hub.waits_for_person(ASLEEP));
    assert!(machine.settled().await.is_empty());
    controller.end(End::Release).await;
}

/// It would leave from there at its time. The check is in the Hub itself, because
/// a move that was stored earlier is no command any more.
#[tokio::test]
async fn only_a_person_moves_a_draft_out_of_a_settled_session() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = settled(directory.path(), &machine, &[ASLEEP]).await;
    controller.add_session("other").await;
    let hub = controller.hub();
    let (later, person) = (
        Utc::now().timestamp_millis() + 3_600_000,
        RequestCaller::Person,
    );
    let (id, text) = (Some("d-1".to_owned()), "later".to_owned());
    let back = Delivery::Back;
    hub.schedule_draft(ASLEEP, None, id, text, vec![], later, back, &person);
    let drafts = async |session: &str| {
        // They are shown when they are stored.
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        hub.queue_and_drafts(session, |_| true).unwrap().1
    };
    let there = drafts(ASLEEP).await;
    assert!(there.len() == 1 && there[0].schedule.is_some());
    for caller in [
        RequestCaller::agent(ASLEEP),
        RequestCaller::agent("other"),
        RequestCaller::Automation,
    ] {
        hub.move_draft(ASLEEP, &there[0].id, "other", &caller);
        assert_eq!(drafts(ASLEEP).await.len(), 1, "{caller:?}");
        assert!(drafts("other").await.is_empty(), "{caller:?}");
    }
    hub.move_draft(ASLEEP, &there[0].id, "other", &person);
    assert!(drafts(ASLEEP).await.is_empty());
    assert!(drafts("other").await[0].schedule.is_some());
    controller.end(End::Release).await;
}
