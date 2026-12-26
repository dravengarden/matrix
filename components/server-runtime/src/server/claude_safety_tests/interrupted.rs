//! An automatic prompt that came back undelivered to an interrupted session.
//! It goes again only when nothing but a restart ended the session's turn, and
//! then through the same gates and the same spacing as every other start.
use std::path::Path;
use std::time::Duration;

use super::hub::HubController;
use super::machine::{Machine, Reported};
use super::{Controller, End};
use crate::account_controls::AccountState;
use crate::acp::AgentCommand;
use crate::agent_model::Status;
use crate::core::{PromptAdmission, RESTART_DETAIL};
use crate::model::ResourceWaitKind;
use crate::prompt_origin::RequestCaller;
use crate::server::client_ws::resume::end_stop_on_resume;

const RESTART: Option<&str> = Some(RESTART_DETAIL);
/// Longer than the time between two starts of one account.
const LONGER_THAN_A_TURN: Duration = Duration::from_secs(25);

/// The sessions in a Controller that has just restarted, so that a start of
/// their account has to wait for its turn.
async fn restarted(directory: &Path, machine: &Machine, sessions: &[&str]) -> HubController {
    let before = HubController::start(directory, machine).await;
    for session in sessions {
        before.add_session(session).await;
    }
    before.end(End::Release).await;
    HubController::start(directory, machine).await
}

async fn interrupted(controller: &HubController, session: &str, detail: Option<&str>) {
    let hub = controller.hub();
    hub.ensure_resident(session, "session_prompt")
        .await
        .unwrap();
    hub.set_status(session, Status::Interrupted, detail.map(str::to_owned));
    assert_eq!(status(controller, session), Status::Interrupted);
}

/// A wakeup of the session, which nobody sent.
fn wake(controller: &HubController, session: &str) {
    wake_again(controller, session, 1);
}

fn wake_again(controller: &HubController, session: &str, time: u8) {
    let id = format!("__wake__{session}-{time}");
    let admitted = controller
        .hub()
        .submit_automatic(session, "go on".into(), id, "schedule");
    assert!(matches!(admitted, PromptAdmission::Accepted { .. }));
}

fn status(controller: &HubController, session: &str) -> Status {
    controller.hub().session_info(session).unwrap().meta.status
}

/// What the session shows while its prompt waits.
fn waits(controller: &HubController, session: &str) -> Option<Option<ResourceWaitKind>> {
    let meta = controller.hub().session_info(session).unwrap().meta;
    meta.resource_wait.map(|_| meta.resource_wait_kind)
}

fn sessions(machine: &Machine) -> Vec<String> {
    let mut sessions: Vec<_> = machine
        .delivered()
        .into_iter()
        .map(|sent| sent.session)
        .collect();
    sessions.sort();
    sessions
}

#[tokio::test]
async fn after_a_restart_alone_returned_prompts_go_once_and_in_turn() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let cut_off = ["claude-1", "claude-2"];
    let controller = restarted(directory.path(), &machine, &cut_off).await;
    for session in cut_off {
        interrupted(&controller, session, RESTART).await;
        wake(&controller, session);
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(machine.delivered().is_empty(), "the spacing holds");
    for session in cut_off {
        assert_eq!(
            waits(&controller, session),
            Some(Some(ResourceWaitKind::StartTurn))
        );
    }
    for sent in 1..=cut_off.len() {
        assert!(
            machine.wait_for(sent).await,
            "{}",
            controller.explain().await
        );
        assert_eq!(machine.settled().await.len(), sent, "one burst");
    }
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(sessions(&machine), cut_off, "each once");
}

#[tokio::test]
async fn a_session_that_was_stopped_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let stopped = [
        ("claude-unknown", None),
        (
            "claude-forced",
            Some("force cancel timed out; recycling session worker"),
        ),
        (
            "claude-reloaded",
            Some("current turn stopped by session reload"),
        ),
        (
            "claude-ended",
            Some("the last turn had stopped before Matrix restarted — it did not finish"),
        ),
        ("claude-asked", RESTART),
    ];
    let names = stopped.map(|(session, _)| session);
    let controller = restarted(directory.path(), &machine, &names).await;
    let hub = controller.hub();
    for (session, detail) in stopped {
        if session == "claude-asked" {
            hub.ensure_resident(session, "session_prompt")
                .await
                .unwrap();
            hub.set_status(session, Status::Busy, None);
            let supervisor = &controller.state().supervisor;
            supervisor.send(session, AgentCommand::Cancel).unwrap();
        }
        interrupted(&controller, session, detail).await;
        wake(&controller, session);
    }
    let all_wait = |controller: &HubController| {
        assert!(machine.delivered().is_empty(), "{:?}", sessions(&machine));
        assert!(machine.asked_to_start().is_empty());
        for session in names {
            let shown = waits(controller, session);
            assert_eq!(shown, Some(Some(ResourceWaitKind::Stopped)), "{session}");
            assert_eq!(controller.seen(session, "go on").0, 1, "{session}");
        }
    };
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    all_wait(&controller);

    // Another restart does not forget why.
    controller.end(End::Release).await;
    let controller = HubController::start(directory.path(), &machine).await;
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    all_wait(&controller);

    // A person sends one of them.
    let hub = controller.hub();
    let (queue, _) = hub.queue_and_drafts("claude-asked", |_| true).unwrap();
    hub.request_send_queued("claude-asked", &queue[0].id, &RequestCaller::Person);
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(sessions(&machine), ["claude-asked"]);

    // That ended the old stop: a restart during the new turn is only a restart.
    controller.end(End::Release).await;
    machine.lose_workers();
    let controller = HubController::start(directory.path(), &machine).await;
    assert_eq!(status(&controller, "claude-asked"), Status::Interrupted);
    wake_again(&controller, "claude-asked", 2);
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(sessions(&machine), ["claude-asked", "claude-asked"]);
}

/// A person's explicit resume ends a stop; a program's, or a pause, does not.
#[tokio::test]
async fn only_a_person_who_resumes_ends_a_stop() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = restarted(directory.path(), &machine, &["claude"]).await;
    let hub = controller.hub();
    hub.ensure_resident("claude", "session_prompt")
        .await
        .unwrap();
    hub.set_status("claude", Status::Busy, None);
    let supervisor = &controller.state().supervisor;
    supervisor.send("claude", AgentCommand::Cancel).unwrap();
    interrupted(&controller, "claude", RESTART).await;
    wake(&controller, "claude");
    let set_paused = |caller: &RequestCaller, paused| {
        end_stop_on_resume(controller.state(), caller, "claude", paused);
        hub.set_paused("claude", paused);
    };
    set_paused(&RequestCaller::Person, true);
    set_paused(&RequestCaller::agent("other"), false);
    set_paused(&RequestCaller::Automation, false);
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert!(machine.asked_to_start().is_empty());
    assert_eq!(
        waits(&controller, "claude"),
        Some(Some(ResourceWaitKind::Stopped))
    );
    set_paused(&RequestCaller::Person, false);
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    assert_eq!(machine.settled().await.len(), 1);
}

/// The worker answers the stop only after the restart was blamed for the end of
/// the turn. The prompt that came back stays then too, also one that waited for
/// its execution Machine, and after another restart.
#[tokio::test]
async fn a_stop_that_is_answered_late_still_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let names = ["claude-turn", "claude-target"];
    let controller = restarted(directory.path(), &machine, &names).await;
    let hub = controller.hub();
    for session in names {
        hub.ensure_resident(session, "session_prompt")
            .await
            .unwrap();
        hub.set_status(session, Status::Busy, None);
        let supervisor = &controller.state().supervisor;
        supervisor.send(session, AgentCommand::Cancel).unwrap();
        interrupted(&controller, session, RESTART).await;
        wake(&controller, session);
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let target = crate::core::TARGET_WAIT_REASON;
    crate::server::session_maintenance::wait(&hub, "claude-target", target);
    for session in names {
        let ended = crate::core::Event::TurnEnd {
            stop_reason: "cancelled".into(),
            usage: None,
        };
        hub.push(session, ended);
        hub.restored_turn_ended(session, false);
        hub.end_turn(session, None, false);
    }
    let all_wait = |controller: &HubController| {
        assert!(machine.delivered().is_empty(), "{:?}", sessions(&machine));
        assert!(machine.asked_to_start().is_empty());
        for session in names {
            let shown = waits(controller, session);
            assert_eq!(shown, Some(Some(ResourceWaitKind::Stopped)), "{session}");
        }
    };
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    all_wait(&controller);
    controller.end(End::Release).await;
    let controller = HubController::start(directory.path(), &machine).await;
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    all_wait(&controller);

    let hub = controller.hub();
    let (queue, _) = hub.queue_and_drafts(names[1], |_| true).unwrap();
    hub.request_send_queued(names[1], &queue[0].id, &RequestCaller::Person);
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(sessions(&machine), [names[1]]);
}

/// The turn finishes although somebody asked to stop it. What waits in the queue
/// then leaves, and a restart in between changes nothing about that.
#[tokio::test]
async fn a_turn_that_finishes_despite_a_stop_lets_the_queue_go_on() {
    for restart in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = HubController::start(directory.path(), &machine).await;
        controller.start_without_gap();
        controller.add_session("claude").await;
        controller.submit("claude", "first", "work").await;
        assert!(machine.wait_for(1).await, "{}", controller.explain().await);
        wake(&controller, "claude");
        machine.settled().await;
        let supervisor = &controller.state().supervisor;
        supervisor.send("claude", AgentCommand::Cancel).unwrap();
        assert!(controller.hub().is_stop_asked("claude"));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(machine.delivered().len(), 1, "restart {restart}");
        let controller = if restart {
            controller.end(End::Release).await;
            machine.finish("claude");
            let next = HubController::start(directory.path(), &machine).await;
            next.start_without_gap();
            next
        } else {
            machine.finish("claude");
            controller
        };
        assert!(machine.wait_for(2).await, "{}", controller.explain().await);
        tokio::time::sleep(LONGER_THAN_A_TURN).await;
        assert_eq!(machine.delivered().len(), 2, "restart {restart}");
        assert!(!controller.hub().is_stop_asked("claude"));
        controller.end(End::Release).await;
    }
}

/// The whole way: two running turns, a stop of one of them that its worker
/// never answers, and a restart in which both workers are gone.
#[tokio::test]
async fn a_stop_that_the_restart_overtook_still_holds() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    for session in ["claude-cut", "claude-stopped"] {
        controller.add_session(session).await;
        controller.submit(session, session, "work").await;
    }
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    machine.settled().await;
    let supervisor = &controller.state().supervisor;
    supervisor
        .send("claude-stopped", AgentCommand::Cancel)
        .unwrap();
    controller.end(End::Release).await;
    machine.lose_workers();

    let controller = HubController::start(directory.path(), &machine).await;
    for session in ["claude-cut", "claude-stopped"] {
        assert_eq!(status(&controller, session), Status::Interrupted);
        wake(&controller, session);
    }
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    let sent = machine.delivered();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!((&*sent[2].session, &*sent[2].text), ("claude-cut", "go on"));
    assert_eq!(
        waits(&controller, "claude-stopped"),
        Some(Some(ResourceWaitKind::Stopped))
    );
}

#[tokio::test]
async fn a_prompt_that_nothing_proves_undelivered_stays() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = restarted(directory.path(), &machine, &["claude"]).await;
    let hub = controller.hub();
    interrupted(&controller, "claude", RESTART).await;
    hub.set_paused("claude", true);
    wake(&controller, "claude");
    // A wait that does not name the prompt.
    crate::server::session_maintenance::wait(&hub, "claude", "waiting for memory");
    hub.set_paused("claude", false);
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert!(machine.delivered().is_empty());
    assert!(machine.asked_to_start().is_empty());
    assert_eq!(controller.seen("claude", "go on").0, 1);
    assert_eq!(waits(&controller, "claude"), None);
}

async fn waits_while(state: AccountState, until: Option<i64>) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = restarted(directory.path(), &machine, &["claude"]).await;
    interrupted(&controller, "claude", RESTART).await;
    wake(&controller, "claude");
    controller.signal_account(state, until).await;
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert!(machine.delivered().is_empty(), "{state:?}");
    assert!(machine.asked_to_start().is_empty(), "{state:?}");
    assert_eq!(waits(&controller, "claude"), Some(None), "{state:?}");
    controller.release_account().await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    assert_eq!(machine.settled().await.len(), 1, "{state:?}");
}

async fn waits_on_a_retired_account() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = restarted(directory.path(), &machine, &[]).await;
    // On the default account, which is retired.
    controller.add_session_of("claude-code", "old").await;
    interrupted(&controller, "old", RESTART).await;
    wake(&controller, "old");
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert!(machine.delivered().is_empty());
    assert!(machine.asked_to_start().is_empty());
    assert_eq!(controller.seen("old", "go on").0, 1);
    assert_eq!(waits(&controller, "old"), Some(None));
}

#[tokio::test]
async fn a_held_limited_or_retired_account_keeps_it_waiting() {
    let hour = chrono::Utc::now().timestamp_millis() + 3_600_000;
    tokio::join!(
        waits_while(AccountState::Suspended, None),
        waits_while(AccountState::VerificationRequired, None),
        waits_while(AccountState::RateLimited, Some(hour)),
        waits_on_a_retired_account(),
    );
}

/// The worker fails at every start. The retry after the restart and the one
/// start after a failure are all that happens without a person.
#[tokio::test]
async fn a_worker_that_never_starts_is_not_started_in_a_loop() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = restarted(directory.path(), &machine, &["claude"]).await;
    machine.refuse_start("claude", Reported::ByWorker, "Internal error: no luck");
    interrupted(&controller, "claude", RESTART).await;
    wake(&controller, "claude");
    tokio::time::sleep(Duration::from_secs(70)).await;
    let starts = machine.launches();
    assert!(
        (1..=2).contains(&starts),
        "{starts} starts\n{}",
        controller.explain().await
    );
    tokio::time::sleep(Duration::from_secs(40)).await;
    assert_eq!(machine.launches(), starts, "it goes on");
    assert!(machine.delivered().is_empty());
    let (queued, drafts, _) = controller.seen("claude", "go on");
    assert_eq!(queued + drafts, 1, "{}", controller.explain().await);
}
