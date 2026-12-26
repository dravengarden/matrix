//! A notice was written, and its connection ended before anybody answered for it. Its
//! stored record is all that is left. This process looks at it after the next connection.

use super::*;
use crate::remote_runtime::RemoteRuntime;
use crate::remote_runtime::notice_recovery::{Left, recover_notices_of_connection};
use crate::server::startup_tasks::lost_handoffs::echoed;

const OTHER: &str = "other";

/// One round for the connection of now.
async fn round(controller: &HubController) -> Left {
    let runtime = controller.state().runtime_router.runtime(MACHINE).unwrap();
    round_on(controller, &runtime).await
}

async fn round_on(controller: &HubController, runtime: &RemoteRuntime) -> Left {
    let (hub, store) = (controller.hub(), controller.store());
    let shown = |session: String, cmid: String| {
        let store = store.clone();
        async move { echoed(Some(&store), &session, &cmid).await }
    };
    recover_notices_of_connection(&hub, &store, runtime, MACHINE, shown).await
}

/// Until nothing is left.
async fn rounds(controller: &HubController) {
    for _ in 0..200 {
        if round(controller).await == Left::Nothing {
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
            assert_ne!(round(&controller).await, Left::More);
            assert_eq!(kept(&controller, S).1.len(), 0);
        }
        assert_eq!(round(&controller).await, Left::Waits);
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
        assert_eq!(round_on(&controller, &runtime).await, Left::Waits);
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
    assert_eq!(round(&controller).await, Left::Nothing);
    assert_eq!(kept(&controller, S), (0, Vec::new(), true));
    let before = asked(&machine);
    let hub = controller.hub();
    let (connections, heard) = (machine.connections(), hub.notice_left());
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
