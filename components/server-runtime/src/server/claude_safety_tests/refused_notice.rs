//! A Machine that refuses the notice of finished work again and again. Every try
//! also declares the session, which may start a worker, so tries must stay few.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use super::hub::HubController;
use super::login::MACHINE;
use super::machine::Machine;
use super::moved_session::PROVIDER as UNPROTECTED;
use super::{Controller as _, End};
use crate::core::Outbound;
use crate::prompt_origin::RequestCaller;
use crate::server::managed_calls::wake_notices_for_machine;

mod reconnected;

const S: &str = "claude";
const CLAUDE: &str = "claude-code";
const NOTICE: &str = "call-notice:refused";
const REASON: &str = "unhanded: machine floor refused";
const FIRST_WAIT: Duration = Duration::from_secs(2);

/// The worker of the session when its notice comes.
#[derive(Clone, Copy, Debug)]
enum Worker {
    Healthy,
    /// The Machine has none, and has not said so.
    Missing,
    /// It has failed, and the Controller has not heard it.
    Crashed,
    /// The same, and the Machine reports the next one before it answers for the notice.
    Replaced,
}

fn count(machine: &Machine, kind: &str) -> usize {
    let commands = machine.commands();
    commands.iter().filter(|c| c.starts_with(kind)).count()
}

async fn until(what: &str, controller: &HubController, done: impl Fn() -> bool) {
    for _ in 0..3_000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}\n{}", controller.explain().await);
}

/// An idle session with a setting its agent does not have yet.
async fn idle_of(provider: &str, directory: &Path, machine: &Machine) -> HubController {
    let controller = HubController::start(directory, machine).await;
    controller.start_without_gap();
    if provider == CLAUDE {
        controller.add_session(S).await;
    } else {
        controller.add_session_of(provider, S).await;
    }
    controller.submit(S, "first", "first").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.finish(S);
    machine.settled().await;
    let option = json!([{"id": "model", "type": "select", "currentValue": "a",
        "options": [{"value": "a", "name": "a"}, {"value": "b", "name": "b"}]}]);
    let hub = controller.hub();
    hub.set_config_options(S, option);
    hub.set_config_preference(S, "model".into(), json!("b"))
        .unwrap();
    controller
}

/// Its notice has just been refused for the first time.
async fn refused(directory: &Path, machine: &Machine, worker: Worker) -> HubController {
    // After a replacement only an unprotected account is tried again.
    let provider = match worker {
        Worker::Replaced => UNPROTECTED,
        _ => CLAUDE,
    };
    let controller = idle_of(provider, directory, machine).await;
    machine.refuse_prompts(Some(REASON));
    match worker {
        Worker::Healthy => {}
        Worker::Missing => machine.lose_workers(),
        Worker::Crashed => machine.crash_unheard(S),
        Worker::Replaced => {
            machine.report_with_prompt();
            machine.crash_unheard(S);
        }
    }
    let (hub, store) = (controller.hub(), controller.store());
    crate::server::managed_calls::complete_and_notify(&hub, &store, S, "refused").await;
    until("the notice is refused", &controller, || {
        machine.refusals() > 0
    })
    .await;
    controller
}

fn queued(controller: &HubController) -> usize {
    let (queue, _) = controller.hub().queue_and_drafts(S, |_| true).unwrap();
    let notices = queue
        .iter()
        .filter(|row| row.cmid.as_deref() == Some(NOTICE));
    notices.count()
}

/// The notice leaves once, and nothing sends it again.
async fn leaves_once(controller: &HubController, machine: &Machine) {
    until("the notice arrives", controller, || {
        machine.delivered().iter().any(|sent| sent.id == NOTICE)
    })
    .await;
    machine.finish_all();
    let sent = machine.settled().await;
    let notices = sent.iter().filter(|sent| sent.id == NOTICE);
    assert_eq!(notices.count(), 1);
    assert_eq!(queued(controller), 0);
}

async fn a_lasting_refusal(worker: Worker) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = refused(directory.path(), &machine, worker).await;
    let started = machine.launches();
    let settings = count(&machine, "set_config_option");
    tokio::time::sleep(Duration::from_secs(12)).await;

    let tries = machine.refused_at(NOTICE);
    let launches = machine.launches();
    let settings = count(&machine, "set_config_option") - settings;
    let said = format!(
        "{worker:?}: {} tries, {started} then {launches} workers, {settings} settings",
        tries.len()
    );
    eprintln!("COUNTED {said}");
    // At 0, 2 and 6 seconds.
    assert!((2..=3).contains(&tries.len()), "{said}");
    let gaps = tries.windows(2).map(|pair| pair[1] - pair[0]);
    for (gap, wait) in gaps.zip([2, 4]) {
        assert!(gap >= Duration::from_secs(wait), "{said}: {gap:?}");
    }
    // The first worker, and one instead of the one that is gone.
    assert!(launches <= 2, "{said}");
    assert!(settings <= tries.len(), "{said}");
    machine.refuse_prompts(None);
    leaves_once(&controller, &machine).await;
}

#[tokio::test]
async fn a_healthy_worker_gets_few_tries() {
    a_lasting_refusal(Worker::Healthy).await;
}

#[tokio::test]
async fn a_missing_worker_gets_few_tries() {
    a_lasting_refusal(Worker::Missing).await;
}

#[tokio::test]
async fn a_crashed_worker_gets_few_tries() {
    a_lasting_refusal(Worker::Crashed).await;
}

/// The Machine reports the new worker after the notice was written for the last one, and
/// before it refuses the notice.
#[tokio::test]
async fn a_notice_is_kept_when_its_new_worker_is_reported_before_the_refusal() {
    a_lasting_refusal(Worker::Replaced).await;
}

/// The same with a new worker for each try: the count and the waits go on.
#[tokio::test]
async fn new_workers_do_not_begin_the_tries_again() {
    let machine = Machine::default();
    let refuse = |machine: &Machine| machine.refuse_prompts(Some(REASON));
    let (_directory, controller) = reported_first_of(UNPROTECTED, &machine, refuse).await;
    let end = Instant::now() + Duration::from_secs(13);
    let mut seen = 0;
    while Instant::now() < end {
        if machine.refusals() > seen {
            seen = machine.refusals();
            machine.crash_unheard(S);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // At 0, 2 and 6 seconds.
    let tries = machine.refused_at(NOTICE);
    assert_eq!(tries.len(), 3, "{}", controller.explain().await);
    assert!(tries[1] - tries[0] >= FIRST_WAIT);
    assert!(tries[2] - tries[1] >= 2 * FIRST_WAIT);
    machine.refuse_prompts(None);
    leaves_once(&controller, &machine).await;
}

/// Its notice leaves in the same order. `prepare` says how the Machine answers.
async fn reported_first(
    machine: &Machine,
    prepare: impl Fn(&Machine),
) -> (tempfile::TempDir, HubController) {
    reported_first_of(CLAUDE, machine, prepare).await
}

async fn reported_first_of(
    provider: &str,
    machine: &Machine,
    prepare: impl Fn(&Machine),
) -> (tempfile::TempDir, HubController) {
    let directory = tempfile::tempdir().unwrap();
    let controller = idle_of(provider, directory.path(), machine).await;
    machine.report_with_prompt();
    machine.crash_unheard(S);
    prepare(machine);
    let (hub, store) = (controller.hub(), controller.store());
    crate::server::managed_calls::complete_and_notify(&hub, &store, S, "refused").await;
    (directory, controller)
}

fn prompts(machine: &Machine) -> usize {
    count(machine, "prompt")
}

/// Whatever drains the queue, no second prompt leaves. The text of the notice is there
/// `drafts` times for a person.
async fn nothing_leaves_again(controller: &HubController, machine: &Machine, drafts: usize) {
    let sent = 2;
    let hub = controller.hub();
    for _ in 0..3 {
        hub.retry_connected_wait(S);
        hub.retry_resource_wait(S);
        hub.wake_queued_call_notice(S, NOTICE);
        machine.settled().await;
    }
    assert_eq!(prompts(machine), sent, "{}", controller.explain().await);
    let (queue, kept) = hub.queue_and_drafts(S, |_| true).unwrap();
    assert_eq!((queue.len(), kept.len()), (0, drafts));
    let whole = |draft: &crate::core::QueuedMessage| draft.text.contains("refused");
    assert!(kept.iter().all(whole), "{kept:?}");
}

/// The same after Matrix stopped and began again.
async fn nor_after_a_restart(controller: HubController, directory: &Path, machine: &Machine) {
    machine.settled().await;
    controller.end(End::Crash).await;
    machine.refuse_prompts(None);
    let controller = HubController::start(directory, machine).await;
    controller.start_without_gap();
    nothing_leaves_again(&controller, machine, 1).await;
}

#[tokio::test]
async fn an_accepted_notice_of_a_replaced_worker_leaves_once() {
    let machine = Machine::default();
    let (_directory, controller) = reported_first(&machine, |_| ()).await;
    leaves_once(&controller, &machine).await;
    nothing_leaves_again(&controller, &machine, 0).await;
}

/// No worker had it, but the account is protected: a person decides, and no frame leaves.
#[tokio::test]
async fn a_clear_refusal_of_a_replaced_worker_waits_for_a_person() {
    let machine = Machine::default();
    let refuse = |machine: &Machine| machine.refuse_prompts(Some(REASON));
    let (directory, mut controller) = reported_first(&machine, refuse).await;
    until("the refusal", &controller, || machine.refusals() == 1).await;
    machine.refuse_prompts(None);
    // Longer than the first two waits.
    tokio::time::sleep(3 * FIRST_WAIT).await;
    nothing_leaves_again(&controller, &machine, 1).await;
    controller.reconnect(&machine).await;
    let (hub, store) = (controller.hub(), controller.store());
    wake_notices_for_machine(&hub, Some(&store), MACHINE).await;
    tokio::time::sleep(3 * FIRST_WAIT).await;
    nothing_leaves_again(&controller, &machine, 1).await;
    nor_after_a_restart(controller, directory.path(), &machine).await;
}

#[tokio::test]
async fn an_unclear_refusal_of_a_replaced_worker_is_not_tried_again() {
    for why in ["delivery_ambiguous: the worker changed", "it did not work"] {
        let machine = Machine::default();
        let refuse = |machine: &Machine| machine.refuse_prompts(Some(why));
        let (directory, controller) = reported_first(&machine, refuse).await;
        until("the refusal", &controller, || machine.refusals() == 1).await;
        nothing_leaves_again(&controller, &machine, 1).await;
        nor_after_a_restart(controller, directory.path(), &machine).await;
    }
}

#[tokio::test]
async fn a_lost_connection_leaves_a_notice_of_a_replaced_worker_unsent() {
    let machine = Machine::default();
    let lose = |machine: &Machine| machine.lose_prompts(true);
    let (directory, mut controller) = reported_first(&machine, lose).await;
    until("it is lost", &controller, || {
        machine.lost_prompt().is_some()
    })
    .await;
    machine.lose_prompts(false);
    controller.reconnect(&machine).await;
    let (hub, store) = (controller.hub(), controller.store());
    wake_notices_for_machine(&hub, Some(&store), MACHINE).await;
    nothing_leaves_again(&controller, &machine, 1).await;
    nor_after_a_restart(controller, directory.path(), &machine).await;
}

/// The former worker says that it never ran the notice, while the Machine still owes its
/// answer. The notice leaves once more, and the end of that wait makes no draft of it.
#[tokio::test]
async fn a_notice_that_its_former_worker_returns_leaves_once_and_has_no_draft() {
    let machine = Machine::default();
    let lose = |machine: &Machine| machine.lose_prompts(true);
    let (_directory, controller) = reported_first(&machine, lose).await;
    until("it is lost", &controller, || {
        machine.lost_prompt().is_some()
    })
    .await;
    let lost = Instant::now();
    machine.lose_prompts(false);
    machine.return_lost_prompt(S, NOTICE);
    leaves_once(&controller, &machine).await;
    assert!(lost.elapsed() >= FIRST_WAIT);
    tokio::time::sleep(Duration::from_secs(32).saturating_sub(lost.elapsed())).await;
    let (queue, kept) = controller.hub().queue_and_drafts(S, |_| true).unwrap();
    assert_eq!((queue.len(), kept.len()), (0, 0));
    assert_eq!(prompts(&machine), 3);
}

/// A Machine that never answers does not occupy the session for good, and the notice
/// stays as a draft: it may have arrived.
#[tokio::test]
async fn a_notice_without_an_answer_ends_as_unknown_and_frees_its_session() {
    let machine = Machine::default();
    let lose = |machine: &Machine| machine.lose_prompts(true);
    let (directory, controller) = reported_first(&machine, lose).await;
    let (hub, store) = (controller.hub(), controller.store());
    until("it is lost", &controller, || {
        machine.lost_prompt().is_some()
    })
    .await;
    machine.lose_prompts(false);
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(hub.session_has_in_flight_prompt(S), "it did not wait");
    until("the session is free", &controller, || {
        !hub.session_has_in_flight_prompt(S)
    })
    .await;
    nothing_leaves_again(&controller, &machine, 1).await;
    let notice = store.call_notice_by_parent_completion_id(S, NOTICE).await;
    let state = notice.unwrap().expect("its row").state;
    assert_eq!(state, crate::store::NoticeDeliveryState::Unknown);
    nor_after_a_restart(controller, directory.path(), &machine).await;
}

/// Each try finds the worker gone again. No try starts more than one, and no two
/// starts come closer than the waits.
#[tokio::test]
async fn a_worker_that_is_always_gone_is_started_seldom() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = refused(directory.path(), &machine, Worker::Missing).await;
    let end = Instant::now() + Duration::from_secs(12);
    let mut seen = 0;
    while Instant::now() < end {
        if machine.refusals() > seen {
            seen = machine.refusals();
            machine.lose_workers();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Without the start for the first prompt.
    let starts: Vec<_> = machine.asked_to_start().into_iter().skip(1).collect();
    eprintln!("COUNTED gone: {seen} tries, {} starts", starts.len());
    assert!(starts.len() <= 3, "{} starts", starts.len());
    for pair in starts.windows(2) {
        assert!(pair[1].1 - pair[0].1 >= FIRST_WAIT);
    }
    machine.refuse_prompts(None);
    leaves_once(&controller, &machine).await;
}

/// Whatever drains the queue meanwhile, the notice waits, and a person's prompt does
/// not.
#[tokio::test]
async fn nothing_shortens_the_wait_and_a_person_does_not_wait() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = refused(directory.path(), &machine, Worker::Healthy).await;
    until("the second refusal", &controller, || {
        machine.refusals() == 2
    })
    .await;
    let hub = controller.hub();
    until("the notice is back", &controller, || {
        queued(&controller) == 1
    })
    .await;
    let agent = RequestCaller::Agent {
        session_id: "other".into(),
    };
    // The fourth refusal: it waits 16 seconds, longer than all of this takes.
    for _ in 0..2 {
        hub.note_notice_refused(S, NOTICE);
    }
    for _ in 0..10 {
        hub.retry_connected_wait(S);
        hub.retry_resource_wait(S);
        hub.retry_explicit_wait(S);
        hub.drain_now(S, &agent);
        hub.wake_queued_call_notice(S, NOTICE);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(machine.refusals(), 2, "tried again too early");
    assert_eq!(queued(&controller), 1);

    machine.refuse_prompts(None);
    let asked = Instant::now();
    controller.submit(S, "person", "from a person").await;
    until("the person's prompt arrives", &controller, || {
        machine.delivered().len() == 2
    })
    .await;
    assert!(asked.elapsed() < Duration::from_secs(10), "it waited");
    assert_eq!(machine.delivered()[1].id, "person");
    machine.finish(S);
    leaves_once(&controller, &machine).await;
}

/// Nine more refusals in a row, without their waits.
async fn give_up(controller: &HubController) {
    until("the notice is back", controller, || queued(controller) == 1).await;
    for _ in 0..9 {
        controller.hub().note_notice_refused(S, NOTICE);
    }
}

/// After ten refusals nothing tries the notice again by itself, and the session says so.
/// When its Machine is there again, it is tried after the first wait.
#[tokio::test]
async fn a_notice_that_is_given_up_waits_for_the_machine() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = refused(directory.path(), &machine, Worker::Healthy).await;
    let mut shown = controller.hub().subscribe();
    give_up(&controller).await;
    let tries = machine.refusals();
    machine.settled().await;
    machine.settled().await;
    assert_eq!(machine.refusals(), tries);
    assert_eq!(queued(&controller), 1, "it is lost");
    let mut told = 0;
    while let Ok(said) = shown.try_recv() {
        told += usize::from(matches!(&**said, Outbound::Error { message, .. }
            if message.contains("refused 10 times")));
    }
    assert_eq!(told, 1);

    machine.refuse_prompts(None);
    let back = Instant::now();
    controller.reconnect(&machine).await;
    // As the real connection does it.
    let (hub, store) = (controller.hub(), controller.store());
    wake_notices_for_machine(&hub, Some(&store), MACHINE).await;
    leaves_once(&controller, &machine).await;
    assert!(back.elapsed() >= FIRST_WAIT);
}

/// A person's message does the same.
#[tokio::test]
async fn a_notice_that_is_given_up_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = refused(directory.path(), &machine, Worker::Healthy).await;
    give_up(&controller).await;
    machine.refuse_prompts(None);
    controller.submit(S, "person", "from a person").await;
    until("the person's prompt arrives", &controller, || {
        machine.delivered().len() == 2
    })
    .await;
    assert_eq!(machine.delivered()[1].id, "person");
    machine.finish(S);
    leaves_once(&controller, &machine).await;
}

/// A new Controller begins the count again, and also waits after its first try.
#[tokio::test]
async fn a_restart_does_not_shorten_the_first_wait() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = refused(directory.path(), &machine, Worker::Healthy).await;
    until("the notice is back", &controller, || {
        queued(&controller) == 1
    })
    .await;
    controller.end(End::Crash).await;
    let before = machine.refusals();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    until("the next refusals", &controller, || {
        machine.refusals() >= before + 2
    })
    .await;
    let tries = machine.refused_at(NOTICE).split_off(before);
    assert!(tries[1] - tries[0] >= FIRST_WAIT);
    machine.refuse_prompts(None);
    leaves_once(&controller, &machine).await;
}
