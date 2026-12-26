//! The rules, for any Session runtime.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use super::machine::{Delivered, Machine, Reported};
use super::{Controller, End, moved_session::PROVIDER};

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

/// Wait until the Machine has got something else than a prompt.
async fn arrives<C: Controller>(controller: &C, what: &str, there: impl Fn() -> bool) {
    let arrived = tokio::time::timeout(Duration::from_secs(60), async {
        while !there() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    if arrived.await.is_err() {
        panic!("{what} did not arrive\n{}", controller.explain().await);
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

    for how in [End::Crash, End::Release, End::Cut, End::Crash] {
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

    for how in [End::Crash, End::Release, End::Cut] {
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
    for how in [End::Crash, End::Release, End::Cut] {
        controller.end(how).await;
        controller = C::start(directory.path(), &machine).await;
        assert_eq!(machine.settled().await.len(), SESSIONS / 2, "{how:?}");
    }
    controller.reconnect(&machine).await;
    assert_eq!(machine.settled().await.len(), SESSIONS / 2, "reconnect");
}

/// A wakeup missed during downtime is sent once, not once per restart. That of
/// Claude is not sent at all, see `wakeups`.
pub(super) async fn an_overdue_wakeup_fires_once<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = C::start(directory.path(), &machine).await;
    controller.add_session_of(PROVIDER, "other").await;
    controller
        .store_overdue_wakeup("other", "check the build")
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

/// Timers that fell due in the Trash, with the Controller up or down, add no
/// prompt: not at the restore, and not at any restart or reconnect after it.
pub(super) async fn timers_missed_in_the_trash_send_nothing_after_restore_and_restart<
    C: Controller,
>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = C::start(directory.path(), &machine).await;
    let due = chrono::Utc::now().timestamp_millis() + 5_000;
    for session in ["claude-up", "claude-down"] {
        controller.add_session(session).await;
        controller.set_timers(session, due).await;
        controller.trash(session, true).await;
    }
    controller.end(End::Crash).await;
    let left = due + 100 - chrono::Utc::now().timestamp_millis();
    tokio::time::sleep(Duration::from_millis(left.max(0).unsigned_abs())).await;
    controller = C::start(directory.path(), &machine).await;
    assert_eq!(machine.settled().await.len(), 0, "still in the Trash");

    let due = chrono::Utc::now().timestamp_millis() + 5_000;
    controller.trash("claude-up", false).await;
    controller.set_timers("claude-up", due).await;
    controller.trash("claude-up", true).await;
    let left = due + 100 - chrono::Utc::now().timestamp_millis();
    tokio::time::sleep(Duration::from_millis(left.max(0).unsigned_abs())).await;
    for session in ["claude-up", "claude-down"] {
        controller.trash(session, false).await;
    }
    assert_eq!(machine.settled().await.len(), 0, "after the restore");

    for how in [End::Crash, End::Release, End::Cut] {
        controller.end(how).await;
        controller = C::start(directory.path(), &machine).await;
        // Longer than overdue timers of one account stay apart.
        tokio::time::sleep(RELEASES_OVER).await;
        assert_eq!(machine.settled().await, [], "{how:?}");
    }
    controller.reconnect(&machine).await;
    assert_eq!(machine.settled().await, [], "reconnect");
    assert_eq!(machine.launches(), 0, "no worker is started either");
    assert_eq!(controller.drafts("claude-down"), 2, "both are kept");
    assert_eq!(controller.drafts("claude-up"), 4, "both are kept twice");

    // Nothing else held them back: what a person sends goes out, alone.
    controller.submit("claude-down", "person", "go on").await;
    reached(&controller, &machine, 1).await;
    assert_eq!(machine.settled().await[0].text, "go on");
    assert_eq!(machine.delivered().len(), 1);
}

/// The timers fire while nothing can leave yet, and only then the session goes to the
/// Trash. The restore, and every start after it, sends none of them.
pub(super) async fn prompts_queued_before_the_trash_are_not_sent_after_the_restore<
    C: Controller,
>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = C::start(directory.path(), &machine).await;
    controller.add_session_of(PROVIDER, "other").await;
    machine.drop_connection();
    let due = chrono::Utc::now().timestamp_millis() + 200;
    controller.set_timers("other", due).await;
    // Each is tried as soon as it is due, and the Trash refuses a session meanwhile. So
    // both have to be back in the queue, not only out of the drafts.
    let waiting = |controller: &C| {
        ["wakeup", "scheduled draft"].map(|text| <[usize; 3]>::from(controller.seen("other", text)))
    };
    let queued = [[1, 0, 0]; 2];
    for _ in 0..500 {
        if waiting(&controller) == queued {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let both = waiting(&controller);
    assert_eq!(both, queued, "both have fired and wait in the queue");
    assert_eq!(machine.delivered().len(), 0);
    controller.trash("other", true).await;
    controller.trash("other", false).await;
    assert_eq!(controller.drafts("other"), 2, "both are kept");
    for how in [End::Crash, End::Release] {
        controller.end(how).await;
        controller = C::start(directory.path(), &machine).await;
        tokio::time::sleep(RELEASES_OVER).await;
        assert_eq!(machine.settled().await, [], "{how:?}");
    }
    controller.submit("other", "person", "go on").await;
    reached(&controller, &machine, 1).await;
    assert_eq!(machine.settled().await[0].text, "go on");
    assert_eq!(machine.delivered().len(), 1);
}

const HELD: [&str; 4] = ["claude-0", "claude-1", "claude-2", "claude-3"];
const UNCERTAIN: &str = "claude-uncertain";
/// Prompts sent before a hold: one per session above and the unanswered one.
const SENT: usize = HELD.len() + 1;
/// Longer than the time between two released sessions.
const RELEASES_OVER: Duration = Duration::from_secs(17);

/// The three refusals, as the worker reports them.
pub(super) fn refusals() -> [String; 3] {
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

/// The record of a hold is gone from the store while the Controller runs. The
/// new sign-in ends the hold of a rejected one, a person every other.
pub(super) async fn a_lost_hold_sends_nothing_until_it_is_really_released<C: Controller>() {
    let [login, person, _] = refusals();
    // A crash in held() stops the SQLite writer immediately. Give the
    // completed turns their full observation window before that crash.
    // Drive only the account timers after both Controllers have restarted.
    let prepare = async |error: String| {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller: C = held(directory.path(), &machine, &error).await;
        (directory, machine, controller)
    };
    let (signed_in, cleared) = tokio::join!(prepare(login), prepare(person));
    let check = async |(_directory, machine, controller): (tempfile::TempDir, Machine, C),
                       by_sign_in: bool| {
        machine.finish(HELD[3]);
        controller.lose_holds().await;
        tokio::time::sleep(RELEASES_OVER).await;
        assert_eq!(machine.settled().await.len(), SENT, "sent while held");
        assert_eq!(
            machine.after_drive().await.len(),
            SENT,
            "late send while held"
        );
        if by_sign_in {
            controller.sign_in_again().await;
        } else {
            controller.release_account().await;
        }
        released(&controller, &machine, 3).await;
        assert_eq!(machine.after_drive().await.len(), SENT + 3, "sent twice");
    };
    super::clock::drive(async {
        tokio::join!(check(signed_in, true), check(cleared, false));
    })
    .await;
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
    let refused = controller.interrupt(HELD[3], "instead").await;
    assert!(refused.is_some(), "interrupted while held");
    controller.ask_aside(HELD[3], "why?").await;
    assert_eq!(machine.settled().await.len(), SENT, "sent while held");
    assert_eq!((machine.cancelled(), machine.asked_aside()), (0, 0));
    assert_eq!(machine.running(), 1, "the turn was not left alone");
    // Both work as before once the account is released.
    controller.release_account().await;
    controller.ask_aside(HELD[3], "why?").await;
    let refused = controller.interrupt(HELD[3], "after the release").await;
    assert_eq!(refused, None);
    let both = || machine.cancelled() >= 1 && machine.asked_aside() >= 1;
    arrives(&controller, "the cancel or the question", both).await;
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
            arrives(&controller, "the start", || machine.launches() >= 2).await;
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

/// All turns end while the Controller or the Machine is away, and a scheduled
/// message comes due. Queued messages and that one leave one by one. `how` the
/// Controller ended, or `None` when only the Machine's connection was lost.
pub(super) async fn after_an_outage_the_sessions_of_an_account_start_in_turn<C: Controller>(
    how: Option<End>,
) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller: C = account_in_use(directory.path(), &machine).await;
    let finish = || HELD.iter().for_each(|session| machine.finish(session));
    let (controller, waiting) = match how {
        Some(how) => {
            controller.add_session("claude-timer").await;
            controller
                .store_overdue_draft("claude-timer", "check the build")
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

/// Two prompts of a session without a worker, the first handed to the
/// connection, whose launch the Machine lost.
async fn launch_lost<C: Controller>(directory: &Path, machine: &Machine, of: Option<&str>) -> C {
    let controller = C::start(directory, machine).await;
    match of {
        Some(provider) => controller.add_session_of(provider, "lost").await,
        None => controller.add_session("lost").await,
    }
    machine.lose_launches(true);
    controller.submit("lost", "first", "first").await;
    controller.submit("lost", "second", "second").await;
    assert_eq!(
        machine.settled().await.len(),
        0,
        "delivered without a worker"
    );
    controller
}

/// Both go out by themselves, once each and in order.
async fn both_go_out<C: Controller>(controller: &C, machine: &Machine) {
    reached(controller, machine, 1).await;
    machine.finish("lost");
    reached(controller, machine, 2).await;
    let ids: Vec<_> = machine
        .settled()
        .await
        .into_iter()
        .map(|it| it.id)
        .collect();
    assert_eq!(ids, ["first", "second"]);
}

/// The connection drops after the launch was sent and before the prompt was.
pub(super) async fn a_prompt_returned_from_a_lost_launch_goes_out_once<C: Controller>(
    of: Option<&str>,
) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller: C = launch_lost(directory.path(), &machine, of).await;
    machine.lose_launches(false);
    controller.reconnect(&machine).await;
    both_go_out(&controller, &machine).await;
}

/// The Controller is released there instead.
pub(super) async fn a_lost_launch_and_a_release_send_the_prompt_once<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = launch_lost(directory.path(), &machine, None).await;
    controller.end(End::Release).await;
    machine.lose_launches(false);
    let controller = C::start(directory.path(), &machine).await;
    both_go_out(&controller, &machine).await;
}

/// It is killed there. The next one cannot tell whether the first prompt was
/// delivered, so neither that nor the one behind it goes out by itself.
pub(super) async fn a_lost_launch_and_a_crash_send_nothing<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = launch_lost(directory.path(), &machine, None).await;
    controller.end(End::Crash).await;
    machine.lose_launches(false);
    let mut controller = C::start(directory.path(), &machine).await;
    assert_eq!(machine.settled().await.len(), 0, "sent after the crash");
    controller.reconnect(&machine).await;
    assert_eq!(machine.settled().await.len(), 0, "sent after a reconnect");
}

/// A launch passed the gates of the queue with `late` and waited for a sign-in
/// when another session was refused. Then the connection was lost.
async fn returned_while_held<C: Controller>(directory: &Path, machine: &Machine) -> C {
    let [_, error, _] = &refusals();
    let [refused, unused, ..] = HELD;
    let mut controller = C::start(directory, machine).await;
    controller.add_session(refused).await;
    controller.submit(refused, "first", "first").await;
    reached(&controller, machine, 1).await;
    controller.add_session(unused).await;
    let login = controller.begin_sign_in().await;
    controller.submit(unused, "late", "late").await;
    controller.submit(unused, "next", "next").await;
    assert_eq!(machine.settled().await.len(), 1, "not waiting");
    machine.fail(refused, error);
    machine.settled().await;
    controller.finish_sign_in(login).await;
    controller.reconnect(machine).await;
    assert_eq!(machine.settled().await.len(), 1, "sent while held");
    controller
}

pub(super) async fn a_prompt_returned_after_the_gate_goes_out_when_released<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = returned_while_held(directory.path(), &machine).await;
    controller.release_account().await;
    reached(&controller, &machine, 2).await;
    let delivered = machine.settled().await;
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[1].id, "late");
}

/// The message behind it goes out in its place.
pub(super) async fn a_returned_prompt_the_owner_cancelled_stays_away<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = returned_while_held(directory.path(), &machine).await;
    controller.cancel(HELD[1], "late").await;
    controller.release_account().await;
    reached(&controller, &machine, 2).await;
    machine.finish(HELD[1]);
    let delivered = machine.settled().await;
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[1].id, "next");
}

/// Every session has handed a prompt over and lost its launch.
async fn all_launches_lost<C: Controller>(
    controller: &C,
    machine: &Machine,
    sessions: &[&'static str],
) {
    machine.lose_launches(true);
    for session in sessions {
        controller.add_session(session).await;
        controller.submit(session, session, "once").await;
    }
    let asked = tokio::time::timeout(Duration::from_secs(60), async {
        while machine.asked_to_start().len() < sessions.len() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    asked.await.expect("every session asks for a worker");
}

/// The sessions asked for a worker since `from`, one per gap.
fn asked_in_turn(machine: &Machine, from: usize) -> Vec<String> {
    let asked = machine.asked_to_start().split_off(from);
    for two in asked.windows(2) {
        let gap = two[1].1 - two[0].1;
        assert!(gap >= Duration::from_secs(14), "one burst: {asked:?}");
    }
    asked.into_iter().map(|(session, _)| session).collect()
}

fn once_each(delivered: &[Delivered], sessions: &[&str]) {
    let mut ids: Vec<_> = delivered.iter().map(|it| it.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, sessions);
}

/// One disconnect returns a prompt to every session of an account. They go out
/// in turn, also when the connection drops twice more meanwhile: once over
/// another lost launch, once between two starts.
pub(super) async fn prompts_returned_together_go_out_in_turn<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = C::start(directory.path(), &machine).await;
    all_launches_lost(&controller, &machine, &HELD).await;
    let before = machine.asked_to_start().len();
    controller.reconnect(&machine).await;
    let again = tokio::time::timeout(Duration::from_secs(60), async {
        while machine.asked_to_start().len() == before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    again.await.expect("the first of them starts again");
    assert_eq!(machine.settled().await.len(), 0);
    machine.lose_launches(false);
    controller.reconnect(&machine).await;
    reached(&controller, &machine, 2).await;
    controller.reconnect(&machine).await;
    for sent in 3..=HELD.len() {
        reached(&controller, &machine, sent).await;
    }
    once_each(&machine.settled().await, &HELD);
    assert_eq!(asked_in_turn(&machine, before).len(), HELD.len() + 1);
    // Nothing is left to go out again.
    controller.reconnect(&machine).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    once_each(&machine.settled().await, &HELD);
    assert_eq!(machine.overlapping(), 0);
}

/// The account was refused before the disconnect.
pub(super) async fn prompts_returned_together_wait_for_the_hold<C: Controller>() {
    let [_, error, _] = &refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = C::start(directory.path(), &machine).await;
    let (refused, returned) = HELD.split_first().unwrap();
    controller.add_session(refused).await;
    controller.submit(refused, refused, "once").await;
    reached(&controller, &machine, 1).await;
    machine.lose_launches(true);
    for session in returned {
        controller.add_session(session).await;
        controller.submit(session, session, "once").await;
    }
    let all = || machine.asked_to_start().len() >= HELD.len();
    arrives(&controller, "a start", all).await;
    assert_eq!(machine.settled().await.len(), 1);
    assert_eq!(machine.asked_to_start().len(), HELD.len());
    machine.fail(refused, error);
    machine.settled().await;
    machine.lose_launches(false);
    for _ in 0..2 {
        controller.reconnect(&machine).await;
        tokio::time::sleep(Duration::from_secs(20)).await;
        assert_eq!(machine.settled().await.len(), 1, "sent while held");
        assert_eq!(machine.asked_to_start().len(), HELD.len(), "started");
    }
    controller.release_account().await;
    for sent in 2..=HELD.len() {
        reached(&controller, &machine, sent).await;
    }
    once_each(&machine.settled().await, &HELD);
    // Which session is first is not fixed.
    let mut asked = asked_in_turn(&machine, HELD.len());
    asked.sort_unstable();
    assert_eq!(asked, returned);
}

/// The same disconnect ends one transmission that had begun and returns the
/// prompt of another session.
pub(super) async fn a_prompt_whose_transmission_began_stays_a_draft<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = C::start(directory.path(), &machine).await;
    let [uncertain, returned, ..] = HELD;
    controller.add_session(uncertain).await;
    machine.set_silent(true);
    controller.submit(uncertain, uncertain, "once").await;
    reached(&controller, &machine, 1).await;
    machine.set_silent(false);
    machine.lose_launches(true);
    controller.add_session(returned).await;
    controller.submit(returned, returned, "once").await;
    assert_eq!(machine.settled().await.len(), 1);
    machine.lose_launches(false);
    for _ in 0..2 {
        controller.reconnect(&machine).await;
        reached(&controller, &machine, 2).await;
        tokio::time::sleep(Duration::from_secs(20)).await;
        once_each(&machine.settled().await, &[uncertain, returned]);
        assert_eq!(controller.drafts(uncertain), 1);
        assert_eq!(controller.drafts(returned), 0);
    }
}

/// Whatever happens later, the owner finds the lost prompt in one draft and
/// nothing sends it: not another restart, not the client that repeats it.
async fn stays_one_draft<C: Controller>(
    mut controller: C,
    directory: &Path,
    machine: &Machine,
    (session, id): (&str, &str),
) {
    let sent = machine.settled().await.len();
    for how in [End::Release, End::Cut, End::Crash] {
        assert_eq!(controller.seen(session, id), (0, 1, 0), "before {how:?}");
        controller.submit(session, id, id).await;
        controller.end(how).await;
        controller = C::start(directory, machine).await;
        assert!(!controller.settle_handoffs(false).await);
        controller.submit(session, id, id).await;
        controller.reconnect(machine).await;
        assert_eq!(machine.settled().await.len(), sent, "sent after {how:?}");
        assert_eq!(controller.seen(session, id), (0, 1, 0), "after {how:?}");
    }
}

/// The worker lives on and runs it, but the Controller was killed first.
pub(super) async fn a_crash_before_the_worker_answers_leaves_the_prompt_in_the_transcript<
    C: Controller,
>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = C::start(directory.path(), &machine).await;
    controller.add_session("claude").await;
    machine.hold_events(true);
    controller.submit("claude", "prompt", "prompt").await;
    reached(&controller, &machine, 1).await;
    assert_eq!(controller.seen("claude", "prompt"), (0, 0, 0));
    controller.end(End::Crash).await;
    machine.hold_events(false);
    let controller = C::start(directory.path(), &machine).await;
    assert_eq!(machine.settled().await.len(), 1);
    assert!(!controller.settle_handoffs(false).await);
    assert_eq!(controller.seen("claude", "prompt"), (0, 0, 1));
    assert_eq!(controller.drafts("claude"), 0);
}

/// An idle worker whose next prompt never reached it, and the end of the
/// Controller that sent it.
async fn prompt_lost<C: Controller>(directory: &Path, machine: &Machine) -> C {
    let controller = C::start(directory, machine).await;
    controller.add_session("claude").await;
    controller.submit("claude", "before", "before").await;
    reached(&controller, machine, 1).await;
    machine.finish("claude");
    machine.settled().await;
    machine.lose_prompts(true);
    controller.submit("claude", "prompt", "prompt").await;
    arrives(&controller, "the lost prompt", || {
        machine.lost_prompt().is_some()
    })
    .await;
    machine.settled().await;
    controller.end(End::Crash).await;
    machine.lose_prompts(false);
    C::start(directory, machine).await
}

pub(super) async fn a_crash_after_a_lost_prompt_leaves_one_draft<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller: C = prompt_lost(directory.path(), &machine).await;
    controller.reconnect(&machine).await;
    machine.settled().await;
    // The Machine has nothing to say about it, however long one waits.
    assert_eq!(controller.seen("claude", "prompt"), (0, 0, 0));
    assert!(!controller.settle_handoffs(false).await);
    let lost = ("claude", "prompt");
    stays_one_draft(controller, directory.path(), &machine, lost).await;
}

/// The launch was lost with the prompt behind it.
pub(super) async fn a_crash_without_a_worker_leaves_one_draft<C: Controller>(of: Option<&str>) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller: C = launch_lost(directory.path(), &machine, of).await;
    controller.end(End::Crash).await;
    machine.lose_launches(false);
    let mut controller = C::start(directory.path(), &machine).await;
    controller.reconnect(&machine).await;
    machine.settled().await;
    assert_eq!(controller.seen("lost", "first"), (0, 0, 0));
    assert!(!controller.settle_handoffs(false).await);
    assert_eq!(controller.seen("lost", "second"), (1, 0, 0));
    stays_one_draft(controller, directory.path(), &machine, ("lost", "first")).await;
}

/// The Machine is gone for long. When it comes back its worker returns the
/// prompt, which the owner has had as a draft since.
pub(super) async fn a_crash_and_an_absent_machine_leave_one_draft<C: Controller>() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller: C = prompt_lost(directory.path(), &machine).await;
    machine.drop_connection();
    machine.settled().await;
    assert!(controller.settle_handoffs(false).await, "decided too early");
    assert_eq!(controller.seen("claude", "prompt"), (0, 0, 0));
    assert!(!controller.settle_handoffs(true).await);
    assert_eq!(controller.seen("claude", "prompt"), (0, 1, 0));
    let command = machine.lost_prompt().unwrap();
    machine.return_prompt("claude", &command, "prompt", "prompt");
    controller.reconnect(&machine).await;
    let lost = ("claude", "prompt");
    stays_one_draft(controller, directory.path(), &machine, lost).await;
}

/// The absent Machine comes back, and its worker had the prompt all along.
pub(super) async fn a_late_echo_takes_an_unchanged_draft_away<C: Controller>() {
    for edited in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = C::start(directory.path(), &machine).await;
        controller.add_session("claude").await;
        machine.hold_events(true);
        controller.submit("claude", "prompt", "prompt").await;
        reached(&controller, &machine, 1).await;
        controller.end(End::Crash).await;
        let mut controller = C::start(directory.path(), &machine).await;
        assert!(controller.settle_handoffs(false).await, "its turn runs");
        assert_eq!(controller.seen("claude", "prompt"), (0, 0, 0));
        machine.drop_connection();
        machine.settled().await;
        assert!(!controller.settle_handoffs(true).await);
        assert_eq!(controller.seen("claude", "prompt"), (0, 1, 0));
        if edited {
            controller.edit_drafts("claude", "changed");
        }
        machine.hold_events(false);
        controller.reconnect(&machine).await;
        assert_eq!(machine.settled().await.len(), 1, "sent again");
        assert_eq!(controller.seen("claude", "prompt"), (0, 0, 1));
        assert_eq!(controller.drafts("claude"), usize::from(edited));
    }
}
