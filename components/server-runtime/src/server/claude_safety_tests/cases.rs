//! The rules, for any Session runtime.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use super::machine::{Delivered, Machine, Reported};
use super::{Controller, End};

const SESSIONS: usize = 40;

fn names() -> Vec<String> {
    (0..SESSIONS).map(|n| format!("claude-{n:02}")).collect()
}

/// Wait until the Machine has received `count` prompts.
async fn reached<C: Controller>(controller: &C, machine: &Machine, count: usize) {
    if !machine.wait_for(count).await {
        panic!(
            "expected {count} prompts, got {:?}\nframes: {:?}\n{}",
            machine.delivered(),
            machine.frames(),
            controller.explain().await
        );
    }
}

fn per_message(delivered: &[Delivered]) -> BTreeMap<(&str, &str), usize> {
    let mut counts = BTreeMap::new();
    for prompt in delivered {
        *counts
            .entry((prompt.session.as_str(), prompt.id.as_str()))
            .or_default() += 1;
    }
    counts
}

/// The Machine received a prompt and never answered. No restart, reconnect or
/// repeated client request may send it again: the turn may have run.
pub(super) async fn an_uncertain_send_is_never_repeated<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = C::start(directory.path(), &machine).await;
    controller.add_session("claude").await;
    machine.set_silent(true);
    controller
        .submit("claude", "uncertain", "run it once")
        .await;
    reached(&controller, &machine, 1).await;
    machine.set_silent(false);

    for how in [End::Crash, End::Release, End::Crash] {
        controller.end(how).await;
        controller = C::start(directory.path(), &machine).await;
        controller
            .submit("claude", "uncertain", "run it once")
            .await;
        assert_eq!(machine.settled().await.len(), 1, "sent again after {how:?}");
    }
    controller.reconnect(&machine).await;
    assert_eq!(
        machine.settled().await.len(),
        1,
        "sent again after a reconnect"
    );
}

/// Every session runs a turn and holds one more message.
async fn loaded<C: Controller>(directory: &Path, machine: &Machine) -> C {
    let controller = C::start(directory, machine).await;
    controller.start_without_gap();
    for session in names() {
        controller.add_session(&session).await;
        controller.submit(&session, "first", "first").await;
    }
    reached(&controller, machine, SESSIONS).await;
    for session in names() {
        controller.submit(&session, "second", "second").await;
    }
    assert_eq!(
        machine.settled().await.len(),
        SESSIONS,
        "a busy session is not sent another prompt"
    );
    controller
}

fn assert_each_sent_once(machine: &Machine, delivered: &[Delivered], how: &str) {
    let counts = per_message(delivered);
    assert_eq!(counts.len(), 2 * SESSIONS, "{how}: missing or new prompts");
    assert!(
        counts.values().all(|count| *count == 1),
        "{how}: {counts:?}"
    );
    assert_eq!(machine.overlapping(), 0, "{how}: two turns in one session");
}

/// All turns end at the same moment while the Controller is away, which is
/// also what moving every session at once looks like to the Machine.
pub(super) async fn a_restart_or_a_mass_move_sends_no_more_than_before<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = loaded(directory.path(), &machine).await;
    machine.finish_all();
    reached(&controller, &machine, 2 * SESSIONS).await;
    assert_each_sent_once(&machine, &machine.settled().await, "no restart");
    let before = machine.running();

    for how in [End::Crash, End::Release] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller: C = loaded(directory.path(), &machine).await;
        controller.end(how).await;
        machine.finish_all();
        let controller = C::start(directory.path(), &machine).await;
        controller.start_without_gap();
        reached(&controller, &machine, 2 * SESSIONS).await;
        let delivered = machine.settled().await;
        assert_each_sent_once(&machine, &delivered, &format!("{how:?}"));
        assert!(machine.running() <= before, "{how:?}: more turns at once");
    }

    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller: C = loaded(directory.path(), &machine).await;
    machine.drop_connection();
    machine.finish_all();
    controller.reconnect(&machine).await;
    reached(&controller, &machine, 2 * SESSIONS).await;
    assert_each_sent_once(&machine, &machine.settled().await, "reconnect");
    assert!(machine.running() <= before, "reconnect: more turns at once");
}

/// Sessions with nothing queued stay silent: no resume prompt, no keep-warm,
/// no retry of a finished turn.
pub(super) async fn restarting_and_reconnecting_send_nothing_by_themselves<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = C::start(directory.path(), &machine).await;
    for (n, session) in names().iter().enumerate() {
        controller.add_session(session).await;
        // Half have never had a turn; the others have finished one.
        if n % 2 == 0 {
            controller.submit(session, "only", "only").await;
        }
    }
    reached(&controller, &machine, SESSIONS / 2).await;
    machine.finish_all();
    for how in [End::Crash, End::Release] {
        controller.end(how).await;
        controller = C::start(directory.path(), &machine).await;
        assert_eq!(machine.settled().await.len(), SESSIONS / 2, "{how:?}");
    }
    controller.reconnect(&machine).await;
    assert_eq!(machine.settled().await.len(), SESSIONS / 2, "reconnect");
}

/// A wakeup missed during downtime is sent once, not once per restart.
pub(super) async fn an_overdue_wakeup_fires_once<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = C::start(directory.path(), &machine).await;
    controller.add_session("claude").await;
    controller
        .store_overdue_wakeup("claude", "check the build")
        .await;
    controller.end(End::Crash).await;
    let controller = C::start(directory.path(), &machine).await;
    reached(&controller, &machine, 1).await;
    assert_eq!(machine.settled().await[0].text, "check the build");
    machine.finish_all();
    machine.settled().await;
    controller.end(End::Crash).await;
    let _controller = C::start(directory.path(), &machine).await;
    assert_eq!(machine.settled().await.len(), 1);
}

const HELD: [&str; 4] = ["claude-0", "claude-1", "claude-2", "claude-3"];
const UNCERTAIN: &str = "claude-uncertain";
/// Prompts sent before a hold: one per session above and the unanswered one.
const SENT: usize = HELD.len() + 1;
/// Longer than the time between two released sessions.
const RELEASES_OVER: Duration = Duration::from_secs(17);

/// The three refusals, as the worker reports them.
fn refusals() -> [String; 3] {
    let login = crate::provider::provider_auth_required_detail("claude-code", true);
    let code = |code: &str| {
        format!(
            "Internal error: Claude cannot reply right now.: {{\n  \"errorKind\": \"{code}\"\n}}"
        )
    };
    [
        format!("{login}: \"Authentication required\""),
        code("verification_required"),
        code("account_on_hold"),
    ]
}

/// One session's prompt was never answered. Four more of the same account run
/// a turn and hold one more message each.
async fn account_in_use<C: Controller>(directory: &Path, machine: &Machine) -> C {
    let controller = C::start(directory, machine).await;
    controller.add_session(UNCERTAIN).await;
    machine.set_silent(true);
    controller.submit(UNCERTAIN, "first", "run it once").await;
    reached(&controller, machine, 1).await;
    machine.set_silent(false);
    for session in HELD {
        controller.add_session(session).await;
        controller.submit(session, "first", "first").await;
    }
    reached(&controller, machine, SENT).await;
    for session in HELD {
        controller.submit(session, "second", "second").await;
    }
    assert_eq!(machine.settled().await.len(), SENT);
    controller
}

/// The turn of the first fails with `error`, two end normally and the last
/// one keeps running.
fn end_turns(machine: &Machine, error: &str) {
    machine.fail(HELD[0], error);
    machine.finish(HELD[1]);
    machine.finish(HELD[2]);
}

async fn one_fails<C: Controller>(directory: &Path, machine: &Machine, error: &str) -> C {
    let controller = account_in_use(directory, machine).await;
    end_turns(machine, error);
    controller
}

/// Held, and still held by the next Controller process.
async fn held<C: Controller>(directory: &Path, machine: &Machine, error: &str) -> C {
    let controller: C = one_fails(directory, machine, error).await;
    assert_eq!(machine.settled().await.len(), SENT, "sent while held");
    assert_eq!(machine.running(), 1, "the hold ended a running turn");
    controller.end(End::Crash).await;
    let controller = C::start(directory, machine).await;
    assert_eq!(machine.settled().await.len(), SENT, "a restart sent");
    controller
}

/// The hold is over. `waiting` sessions get their kept message, one by one;
/// the failed and the unanswered prompt are not sent again.
async fn released<C: Controller>(controller: &C, machine: &Machine, waiting: usize) {
    reached(controller, machine, SENT + waiting).await;
    tokio::time::sleep(RELEASES_OVER).await;
    let delivered = machine.settled().await;
    assert_eq!(delivered.len(), SENT + waiting, "{delivered:?}");
    assert!(delivered[SENT..].iter().all(|prompt| prompt.id == "second"));
    assert!(
        per_message(&delivered).values().all(|count| *count == 1),
        "{delivered:?}"
    );
    assert_eq!(machine.overlapping(), 0);
}

pub(super) async fn a_rejected_sign_in_holds_the_account_until_the_next_one<C: Controller>() {
    let [error, ..] = refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = held(directory.path(), &machine, &error).await;
    controller.sign_in_again().await;
    reached(&controller, &machine, SENT + 1).await;
    assert_eq!(machine.settled().await.len(), SENT + 1, "one burst");
    // A worker of the replaced sign-in reports late: no new hold.
    machine.fail(HELD[3], &error);
    released(&controller, &machine, 2).await;
}

pub(super) async fn a_requested_verification_holds_until_a_person_releases_it<C: Controller>() {
    let [_, error, _] = &refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = held(directory.path(), &machine, error).await;
    machine.finish(HELD[3]);
    controller.sign_in_again().await;
    assert_eq!(
        machine.settled().await.len(),
        SENT,
        "a sign-in ended a hold only a person may end"
    );
    controller.release_account().await;
    reached(&controller, &machine, SENT + 1).await;
    assert_eq!(machine.settled().await.len(), SENT + 1, "one burst");
    released(&controller, &machine, 3).await;
}

/// A message for a running turn is not sent into it; it stays queued.
pub(super) async fn steering_waits_for_the_hold_in_the_queue<C: Controller>() {
    let [_, error, _] = &refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = one_fails(directory.path(), &machine, error).await;
    assert_eq!(machine.settled().await.len(), SENT);
    controller.steer(HELD[3], "second").await;
    machine.settled().await;
    assert_eq!(machine.steered(), 0, "sent into the running turn");
    machine.finish(HELD[3]);
    assert_eq!(machine.settled().await.len(), SENT, "sent while held");
    controller.release_account().await;
    released(&controller, &machine, 3).await;
}

/// A prompt and a launch passed the account's gates and then waited for a
/// sign-in. The refusal of another session keeps both with the Controller,
/// also when that sign-in completes; after the release they go out in turn.
pub(super) async fn a_command_past_the_account_gate_still_waits_for_the_hold<C: Controller>() {
    let [_, error, _] = &refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = C::start(directory.path(), &machine).await;
    let [refused, used, unused, _] = HELD;
    for session in [refused, used] {
        controller.add_session(session).await;
        controller.submit(session, "first", "first").await;
    }
    reached(&controller, &machine, 2).await;
    machine.finish(used);
    controller.add_session(unused).await;
    let login = controller.begin_sign_in().await;
    for session in [used, unused] {
        controller.submit(session, "late", "late").await;
    }
    let waiting = machine.settled().await;
    assert_eq!((waiting.len(), machine.launches()), (2, 2), "not waiting");
    machine.fail(refused, error);
    machine.settled().await;
    controller.finish_sign_in(login).await;
    // Longer than the heartbeat that retries what waits for the transport.
    tokio::time::sleep(RELEASES_OVER).await;
    let held = machine.settled().await;
    assert_eq!((held.len(), machine.launches()), (2, 2), "sent while held");
    controller.release_account().await;
    reached(&controller, &machine, 3).await;
    assert_eq!(machine.settled().await.len(), 3, "one burst");
    reached(&controller, &machine, 4).await;
    let delivered = machine.settled().await;
    assert!(delivered[2..].iter().all(|prompt| prompt.id == "late"));
    assert!(per_message(&delivered).values().all(|count| *count == 1));
}

/// Both reach a running worker directly, without the gates of the queue.
pub(super) async fn a_live_worker_is_not_interrupted_or_asked_aside_while_held<C: Controller>() {
    let [_, error, _] = &refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = one_fails(directory.path(), &machine, error).await;
    assert_eq!(machine.settled().await.len(), SENT);
    controller.interrupt(HELD[3], "instead").await;
    controller.ask_aside(HELD[3], "why?").await;
    assert_eq!(machine.settled().await.len(), SENT, "sent while held");
    assert_eq!((machine.cancelled(), machine.asked_aside()), (0, 0));
    assert_eq!(machine.running(), 1, "the turn was not left alone");
    // Both work as before once the account is released.
    controller.release_account().await;
    controller.ask_aside(HELD[3], "why?").await;
    controller.interrupt(HELD[3], "after the release").await;
    machine.settled().await;
    assert_eq!((machine.cancelled(), machine.asked_aside()), (1, 1));
}

/// The refusal happened while the Machine was away, and prompts of other
/// sessions of the account were accepted meanwhile, one without a worker.
pub(super) async fn a_refusal_found_on_reconnect_comes_before_waiting_work<C: Controller>() {
    let [_, error, _] = &refusals();
    let [refused, used, unused, _] = HELD;
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = C::start(directory.path(), &machine).await;
    for session in [refused, used] {
        controller.add_session(session).await;
        controller.submit(session, "first", "first").await;
    }
    controller.add_session(unused).await;
    reached(&controller, &machine, 2).await;
    machine.finish(used);
    machine.settled().await;
    machine.drop_connection();
    machine.fail(refused, error);
    for session in [used, unused] {
        controller.submit(session, "late", "late").await;
    }
    controller.reconnect(&machine).await;
    let held = machine.settled().await;
    assert_eq!((held.len(), machine.launches()), (2, 2), "sent while held");
    controller.release_account().await;
    reached(&controller, &machine, 3).await;
    assert_eq!(machine.settled().await.len(), 3, "one burst");
    reached(&controller, &machine, 4).await;
}

/// The Controller dies after it received the refusal and before the store
/// took the hold. The Machine still has the refusal for the next one.
pub(super) async fn a_crash_before_the_hold_is_stored_loses_no_refusal<C: Controller>() {
    let [_, error, _] = &refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = account_in_use(directory.path(), &machine).await;
    // Kept to the end: a dead process stores nothing later either.
    let _stalled = controller.stall_account_writes().await;
    end_turns(&machine, error);
    tokio::time::sleep(Duration::from_secs(1)).await;
    controller.end(End::Crash).await;
    let controller = C::start(directory.path(), &machine).await;
    assert_eq!(machine.settled().await.len(), SENT, "the hold was lost");
    controller.release_account().await;
    released(&controller, &machine, 2).await;
}

/// No turn ends when the worker is refused before it is ready.
pub(super) async fn a_worker_refused_while_it_starts_holds_the_account<C: Controller>() {
    let [waiting, starting, ..] = HELD;
    for error in refusals() {
        for how in [Reported::ByWorker, Reported::BySnapshot] {
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let controller = C::start(directory.path(), &machine).await;
            for session in [waiting, starting] {
                controller.add_session(session).await;
            }
            controller.submit(waiting, "first", "first").await;
            reached(&controller, &machine, 1).await;
            controller.submit(waiting, "second", "second").await;
            let detail = format!("acp connection: {error}");
            machine.refuse_start(starting, how, &detail);
            controller.submit(starting, "first", "first").await;
            machine.settled().await;
            assert_eq!(machine.launches(), 2, "{how:?} {error}: not started");
            let sent = machine.delivered().len();
            machine.finish(waiting);
            assert_eq!(machine.settled().await.len(), sent, "{how:?} {error}");
        }
    }
}

/// The spacing belongs to the release, not to the reason a session shows.
pub(super) async fn released_sessions_start_in_turn_whatever_they_wait_for<C: Controller>() {
    let [_, error, _] = &refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = one_fails(directory.path(), &machine, error).await;
    assert_eq!(machine.settled().await.len(), SENT);
    controller.run_short_of_memory().await;
    controller.release_account().await;
    controller.run_short_of_memory().await;
    reached(&controller, &machine, SENT + 1).await;
    assert_eq!(machine.settled().await.len(), SENT + 1, "one burst");
    released(&controller, &machine, 2).await;
}

/// All turns end while the Controller or the Machine is away, and a wakeup
/// comes due. Queued messages and the wakeup leave one by one.
pub(super) async fn after_an_outage_the_sessions_of_an_account_start_in_turn<C: Controller>() {
    for how in [Some(End::Crash), Some(End::Release), None] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut controller: C = account_in_use(directory.path(), &machine).await;
        let finish = || HELD.iter().for_each(|session| machine.finish(session));
        let (controller, waiting) = match how {
            Some(how) => {
                controller.add_session("claude-woken").await;
                controller
                    .store_overdue_wakeup("claude-woken", "check the build")
                    .await;
                controller.end(how).await;
                finish();
                (C::start(directory.path(), &machine).await, HELD.len() + 1)
            }
            None => {
                machine.drop_connection();
                finish();
                controller.reconnect(&machine).await;
                (controller, HELD.len())
            }
        };
        for sent in 1..=waiting {
            reached(&controller, &machine, SENT + sent).await;
            assert_eq!(
                machine.settled().await.len(),
                SENT + sent,
                "{how:?}: one burst"
            );
        }
        let delivered = machine.settled().await;
        assert!(
            per_message(&delivered).values().all(|count| *count == 1),
            "{how:?}: {delivered:?}"
        );
        assert_eq!(machine.overlapping(), 0);
    }
}

/// A quota refusal, a server error or text that quotes a code stops one
/// session at most, as today.
pub(super) async fn an_ordinary_failure_holds_no_other_session<C: Controller>() {
    for error in [
        "Internal error: limit: {\"errorKind\": \"rate_limit\"}",
        "Internal error: it said {\"errorKind\": \"verification_required\"}: {\"errorKind\": \"server_error\"}",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller: C = one_fails(directory.path(), &machine, error).await;
        reached(&controller, &machine, SENT + 2).await;
    }
}
