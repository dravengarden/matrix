//! A notice was written, and its connection ended before anybody answered for it. Its
//! stored record is all that is left. This process looks at it after the next connection.

use std::sync::Arc;

use super::*;
use crate::remote_runtime::{RemoteRuntime, notice_recovery::Look};
use crate::server::delivery_checks::{after_reconnect, something_left};
use crate::server::startup_tasks::{keep_reconciling, reconcile_runtimes};

const OTHER: &str = "other";

/// The first round of a sweep, for the connection of now.
async fn round(controller: &HubController) -> Option<Duration> {
    let runtime = controller.state().runtime_router.runtime(MACHINE).unwrap();
    round_on(controller, &runtime).await
}

async fn round_on(controller: &HubController, runtime: &Arc<RemoteRuntime>) -> Option<Duration> {
    let (hub, store) = (controller.hub(), controller.store());
    after_reconnect(&hub, Some(&store), runtime, MACHINE, &mut Look::default()).await
}

/// Until nothing is left.
async fn rounds(controller: &HubController) {
    for _ in 0..200 {
        if round(controller).await.is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("it still waits\n{}", controller.explain().await);
}

/// The same, and this many drafts are shown, which is after the Store has them.
async fn drafted(controller: &HubController, session: &str, count: usize) {
    rounds(controller).await;
    until("its drafts are shown", controller, || {
        kept(controller, session).1.len() == count
    })
    .await;
}

/// The queued notices, the texts of the drafts, and whether a record is left.
fn kept(controller: &HubController, session: &str) -> (usize, Vec<String>, bool) {
    let hub = controller.hub();
    let (queue, drafts) = hub.queue_and_drafts(session, |_| true).unwrap();
    let record = hub.setting(&crate::store::persisted_in_flight_key(session));
    let record = crate::store::parse_persisted_in_flight_state(record.as_ref());
    let drafts = drafts.into_iter().map(|draft| draft.text).collect();
    (queue.len(), drafts, !record.prompts.is_empty())
}

async fn tell(controller: &HubController, session: &str, call: &str) {
    let (hub, store) = (controller.hub(), controller.store());
    crate::server::managed_calls::complete_and_notify(&hub, &store, session, call).await;
}

/// The notice is lost on its way, and the connection with it.
async fn lost(controller: &mut HubController, machine: &Machine, worker: Worker) {
    machine.lose_prompts(true);
    tell(controller, S, "refused").await;
    until("it is lost", controller, || machine.lost_prompt().is_some()).await;
    match worker {
        Worker::Crashed => machine.crash_unheard(S),
        Worker::Missing => machine.lose_workers(),
        _ => {}
    }
    machine.lose_prompts(false);
    controller.reconnect(machine).await;
}

/// What the Machine was asked for, without acknowledgements.
fn asked(machine: &Machine) -> (usize, usize, usize) {
    let starts = machine.asked_to_start().len();
    (machine.launches(), starts, prompts(machine))
}

/// The last activity of the session, and its account as it is stored.
async fn quiet(controller: &HubController) -> (Option<Instant>, String) {
    let account = crate::server::claude_safety_tests::login::profile(&controller.store()).await;
    let session = controller.hub().session_last_activity(S);
    (session, format!("{account:?}"))
}

#[tokio::test]
async fn a_notice_that_was_lost_with_its_connection_is_one_draft() {
    for worker in [Worker::Healthy, Worker::Crashed, Worker::Missing] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut controller = idle_of(CLAUDE, directory.path(), &machine).await;
        lost(&mut controller, &machine, worker).await;
        machine.settled().await;
        assert_eq!(kept(&controller, S), (0, Vec::new(), true), "{worker:?}");
        let before = asked(&machine);
        let rest = quiet(&controller).await;
        for step in 0..3 {
            drafted(&controller, S, 1).await;
            if step == 0 {
                assert_eq!(quiet(&controller).await, rest, "{worker:?}");
            }
            let (queued, drafts, record) = kept(&controller, S);
            assert_eq!((queued, drafts.len(), record), (0, 1, false), "{worker:?}");
            assert!(drafts[0].contains("refused"), "{drafts:?}");
            // As the real connection does it.
            let (hub, store) = (controller.hub(), controller.store());
            wake_notices_for_machine(&hub, Some(&store), MACHINE).await;
            machine.settled().await;
            assert_eq!(asked(&machine), before, "{worker:?}");
            controller.reconnect(&machine).await;
        }
        controller.end(End::Crash).await;
        let controller = HubController::start(directory.path(), &machine).await;
        controller.start_without_gap();
        drafted(&controller, S, 1).await;
        assert_eq!(kept(&controller, S).1.len(), 1, "{worker:?}");
        assert_eq!(asked(&machine), before, "{worker:?}");
    }
}

/// The worker has it and runs it. Each connection ends before the Controller hears that.
#[tokio::test]
async fn a_flapping_connection_makes_no_draft_of_a_notice_that_its_worker_has() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = idle_of(CLAUDE, directory.path(), &machine).await;
    machine.hold_events(true);
    tell(&controller, S, "refused").await;
    until("it arrives", &controller, || {
        machine.delivered().iter().any(|sent| sent.id == NOTICE)
    })
    .await;
    for _ in 0..3 {
        controller.reconnect(&machine).await;
        for _ in 0..5 {
            round(&controller).await;
            assert_eq!(kept(&controller, S).1.len(), 0);
        }
        assert!(round(&controller).await.is_some());
        assert!(kept(&controller, S).2);
    }
    machine.send_held(S);
    rounds(&controller).await;
    machine.finish(S);
    machine.settled().await;
    rounds(&controller).await;
    assert_eq!(kept(&controller, S), (0, Vec::new(), false));
    let left = machine.delivered();
    let notices = left.iter().filter(|sent| sent.id == NOTICE);
    assert_eq!(notices.count(), 1);
}

/// The worker says that it has nothing, and shows the notice after all.
#[tokio::test]
async fn a_late_echo_takes_the_draft_of_a_notice_back() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = idle_of(CLAUDE, directory.path(), &machine).await;
    lost(&mut controller, &machine, Worker::Healthy).await;
    drafted(&controller, S, 1).await;
    let before = asked(&machine);
    let (_, drafts, _) = kept(&controller, S);
    assert_eq!(drafts.len(), 1);
    machine.echo(S, NOTICE, &drafts[0]);
    until("the draft goes", &controller, || {
        kept(&controller, S).1.is_empty()
    })
    .await;
    rounds(&controller).await;
    machine.settled().await;
    assert_eq!(kept(&controller, S), (0, Vec::new(), false));
    assert_eq!(asked(&machine), before);
}

/// Both lose a notice. Two rounds run at the same time, as after a start.
#[tokio::test]
async fn two_sessions_and_two_rounds_make_one_draft_each() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = idle_of(CLAUDE, directory.path(), &machine).await;
    controller.add_session(OTHER).await;
    controller.submit(OTHER, "second", "second").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    machine.finish(OTHER);
    machine.settled().await;
    machine.lose_prompts(true);
    tell(&controller, S, "refused").await;
    until("it is lost", &controller, || {
        machine.lost_prompt().is_some()
    })
    .await;
    let first = machine.lost_prompt();
    tell(&controller, OTHER, "refused-too").await;
    until("the other is lost", &controller, || {
        machine.lost_prompt() != first
    })
    .await;
    machine.lose_prompts(false);
    controller.reconnect(&machine).await;
    let before = asked(&machine);
    tokio::join!(rounds(&controller), rounds(&controller));
    machine.settled().await;
    for session in [S, OTHER] {
        drafted(&controller, session, 1).await;
        let (queued, drafts, record) = kept(&controller, session);
        assert_eq!((queued, drafts.len(), record), (0, 1, false), "{session}");
    }
    assert_eq!(asked(&machine), before);
}

/// The other one runs, and its events do not come.
#[tokio::test]
async fn a_busy_session_does_not_delay_the_notice_of_another() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = idle_of(CLAUDE, directory.path(), &machine).await;
    controller.add_session(OTHER).await;
    controller.submit(OTHER, "second", "second").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    machine.settled().await;
    machine.hold_events(true);
    machine.say(OTHER, "message", "still at it");
    lost(&mut controller, &machine, Worker::Healthy).await;
    let runtime = controller.state().runtime_router.runtime(MACHINE).unwrap();
    until("the first is known", &controller, || {
        runtime.owner_after_repeats(S).is_ok()
    })
    .await;
    assert!(runtime.owner_after_repeats(OTHER).is_err());
    drafted(&controller, S, 1).await;
}

#[tokio::test]
async fn a_notice_waits_as_long_as_its_machine_is_away() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = idle_of(CLAUDE, directory.path(), &machine).await;
    machine.lose_prompts(true);
    tell(&controller, S, "refused").await;
    until("it is lost", &controller, || {
        machine.lost_prompt().is_some()
    })
    .await;
    machine.lose_prompts(false);
    controller.reconnect(&machine).await;
    let runtime = controller.state().runtime_router.runtime(MACHINE).unwrap();
    controller.disconnect();
    for _ in 0..3 {
        assert!(round_on(&controller, &runtime).await.is_some());
        assert_eq!(kept(&controller, S), (0, Vec::new(), true));
    }
    controller.reconnect(&machine).await;
    drafted(&controller, S, 1).await;
}

/// The worker had accepted the notice, and ended before it showed it. The connection stays.
/// Another worker, if there is one, never had it.
#[tokio::test]
async fn a_notice_that_ended_with_its_worker_is_one_draft_without_a_new_connection() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = idle_of(CLAUDE, directory.path(), &machine).await;
    tell(&controller, S, "refused").await;
    until("it arrives", &controller, || {
        machine.delivered().iter().any(|sent| sent.id == NOTICE)
    })
    .await;
    machine.settled().await;
    // As long as the worker is there, it is not lost.
    assert_eq!(round(&controller).await, None);
    assert_eq!(kept(&controller, S), (0, Vec::new(), true));
    let before = asked(&machine);
    let hub = controller.hub();
    let (connections, heard) = (machine.connections(), something_left(&hub));
    machine.crash_worker(S);
    tokio::time::timeout(Duration::from_secs(20), heard)
        .await
        .expect("the end of the worker asks for a round");
    for _ in 0..3 {
        drafted(&controller, S, 1).await;
        let (queued, drafts, record) = kept(&controller, S);
        assert_eq!((queued, drafts.len(), record), (0, 1, false));
        machine.settled().await;
    }
    assert_eq!(asked(&machine), before);
    assert_eq!(machine.connections(), connections);
}

/// The tasks of a real start, for a Machine that is connected as an enrolled one is.
fn begin(controller: &HubController) -> tokio::sync::watch::Sender<bool> {
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let state = controller.state();
    let (control, router) = (&state.machine_control, &state.runtime_router);
    let store = controller.store();
    let wait = Duration::ZERO;
    keep_reconciling(&state.hub, Some(&store), control, router, &stopped, wait);
    stop
}

/// It has been connected for longer than a worker needs to come back.
fn connected_for_long(controller: &HubController) {
    let control = &controller.state().machine_control;
    let (sender, _) = tokio::sync::mpsc::unbounded_channel();
    let version = crate::machine_protocol::MACHINE_PROTOCOL_VERSION;
    control.install(MACHINE.into(), "epoch".into(), false, version, sender);
    control.age_connection(MACHINE, Duration::from_secs(60));
}

/// The start does not go on for a notice whose Machine is away. The tasks that a real start
/// leaves running find it when the Machine is back, and only after its worker has repeated
/// what it did.
#[tokio::test]
async fn a_notice_of_the_process_before_waits_without_holding_up_the_start() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = idle_of(CLAUDE, directory.path(), &machine).await;
    machine.lose_prompts(true);
    tell(&controller, S, "refused").await;
    until("it is lost", &controller, || {
        machine.lost_prompt().is_some()
    })
    .await;
    machine.lose_prompts(false);
    // The start also waits for the Machine of a session that is stored as running.
    let hub = controller.hub();
    hub.set_status(S, crate::agent_model::Status::Exited, None);
    let stored = hub.session_store_barrier(S).unwrap();
    assert!(stored.await.unwrap().unwrap());
    controller.end(End::Crash).await;

    let mut controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    controller.disconnect();
    let state = controller.state();
    let (_stop, stopped) = tokio::sync::watch::channel(false);
    let started = reconcile_runtimes(
        &state.hub,
        Some(&controller.store()),
        &state.machine_control,
        &state.runtime_router,
        &stopped,
        Duration::ZERO,
    );
    let ended = tokio::time::timeout(Duration::from_secs(20), started).await;
    ended.expect("the start ends").unwrap();
    assert_eq!(kept(&controller, S), (0, Vec::new(), true));

    let _running = begin(&controller);
    controller.reconnect(&machine).await;
    connected_for_long(&controller);
    let before = asked(&machine);
    // Nobody knows whether the idle worker still has events to repeat.
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(kept(&controller, S), (0, Vec::new(), true));
    }
    // It has been quiet for long enough.
    let runtime = controller.state().runtime_router.runtime(MACHINE).unwrap();
    runtime.age_quiet_workers(Duration::from_secs(60));
    until("the draft is shown", &controller, || {
        kept(&controller, S).1.len() == 1
    })
    .await;
    let (_, drafts, record) = kept(&controller, S);
    assert!(!record);
    assert_eq!(asked(&machine), before);
    // It had the notice after all.
    machine.echo(S, NOTICE, &drafts[0]);
    until("the draft goes", &controller, || {
        kept(&controller, S).1.is_empty()
    })
    .await;
    assert_eq!(asked(&machine), before);
    assert_eq!(
        machine
            .delivered()
            .iter()
            .filter(|sent| sent.id == NOTICE)
            .count(),
        0
    );
}

/// What a person did with the draft of a notice before its echo came after all.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    Edited,
    Sent,
    /// Nothing, but Matrix started again.
    Restarted,
}

/// The draft says that the agent may have the notice, only a person sends it, and it goes
/// only while nobody has touched it.
#[tokio::test]
async fn the_draft_of_a_notice_belongs_to_a_person() {
    for then in [Then::Edited, Then::Sent, Then::Restarted] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut controller = idle_of(CLAUDE, directory.path(), &machine).await;
        lost(&mut controller, &machine, Worker::Healthy).await;
        drafted(&controller, S, 1).await;
        let before = asked(&machine);
        let text = kept(&controller, S).1.remove(0);
        // Not even a person who sends all drafts at once.
        let person = &crate::prompt_origin::RequestCaller::Person;
        controller.hub().activate_all_drafts(S, person);
        machine.settled().await;
        assert_eq!(asked(&machine), before, "{then:?}");
        let mut expected = vec![text.clone()];
        match then {
            Then::Edited => {
                controller.edit_drafts(S, "in other words");
                expected = vec!["in other words".to_owned()];
            }
            Then::Sent => {
                let id = marked(&controller);
                let own = Some("sent-by-a-person".to_owned());
                controller.hub().activate_draft(S, &id, own, person);
                until("it leaves", &controller, || {
                    prompts(&machine) == before.2 + 1
                })
                .await;
                machine.settled().await;
                expected.clear();
            }
            Then::Restarted => {
                controller.end(End::Crash).await;
                controller = HubController::start(directory.path(), &machine).await;
                controller.start_without_gap();
                machine.settled().await;
            }
        }
        let before = asked(&machine);
        machine.echo(S, NOTICE, &text);
        machine.settled().await;
        rounds(&controller).await;
        assert_eq!(kept(&controller, S).1, expected, "{then:?}");
        assert_eq!(asked(&machine), before, "{then:?}");
        if then != Then::Sent {
            marked(&controller);
        }
    }
}

/// The ID of the only draft. Its prefix is what clients show as "may already have it".
fn marked(controller: &HubController) -> String {
    let (_, drafts) = controller.hub().queue_and_drafts(S, |_| true).unwrap();
    assert_eq!(drafts.len(), 1);
    assert!(
        drafts[0].id.starts_with("recovery-notice-"),
        "{}",
        drafts[0].id
    );
    drafts[0].id.clone()
}

/// Its worker ran the notice while Matrix was away, and is idle again. The Machine says so
/// before it repeats what the worker did, which here takes longer than the start waits.
#[tokio::test]
async fn a_start_waits_for_what_the_worker_did_meanwhile() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = idle_of(CLAUDE, directory.path(), &machine).await;
    machine.hold_events(true);
    tell(&controller, S, "refused").await;
    until("it arrives", &controller, || {
        machine.delivered().iter().any(|sent| sent.id == NOTICE)
    })
    .await;
    machine.finish(S);
    controller.end(End::Crash).await;

    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    connected_for_long(&controller);
    let _running = begin(&controller);
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(kept(&controller, S), (0, Vec::new(), true));
    }
    machine.hold_events(false);
    machine.send_held(S);
    until("its record goes", &controller, || !kept(&controller, S).2).await;
    machine.settled().await;
    assert_eq!(kept(&controller, S), (0, Vec::new(), false));
}
