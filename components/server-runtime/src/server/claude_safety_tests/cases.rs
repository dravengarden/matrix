//! The rules, for any Session runtime.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use super::machine::{Delivered, Machine};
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

/// One session's prompt was never answered. Four more of the same account run
/// a turn and hold one more message each; the turn of the first fails with
/// `error`, two end normally and the last one keeps running.
async fn one_fails<C: Controller>(directory: &Path, machine: &Machine, error: &str) -> C {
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
    machine.fail(HELD[0], error);
    machine.finish(HELD[1]);
    machine.finish(HELD[2]);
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
    let error = crate::provider::provider_auth_required_detail("claude-code", true);
    let error = format!("{error}: \"Authentication required\"");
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
    let error = "Internal error: API Error: Your account can't receive replies right now.: \
                 {\n  \"errorKind\": \"verification_required\"\n}";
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
