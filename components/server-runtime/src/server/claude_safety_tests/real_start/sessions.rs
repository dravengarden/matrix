//! A session goes to its actor and back while Controllers start, stop and are
//! killed. Every Controller here begins as `serve` does, and moves the session
//! as the operator's endpoint does.
use std::os::unix::process::ExitStatusExt as _;
use std::path::PathBuf;
use std::process::Stdio;

use serde_json::{Value, json};

use super::*;
use crate::core::{NamedReleaseCarry, PromptAdmission};
use crate::matrix_session_rules::session::{Command as Rule, Release};
use crate::model::Delivery;
use crate::prompt_origin::RequestCaller;
use crate::server::actor_commands::{ActorCommand, Answer};
use crate::server::claude_safety_tests::moved_session::owner;
use crate::server::client_commands::actor::{Admission, Place, submit};
use crate::server::library::tests::move_all_to;
use crate::server::session_actor::deleting;
use crate::server::session_actor::import::rehearsal::rehearse_copy;
use crate::server::session_actor::returning::Draft;
use crate::server::session_actor::service::runs::SessionMoves;
use crate::server::session_trash;
use crate::session_rows::Gate as SessionGate;
use crate::store::fixtures::leave_one_connection;
use crate::store::preferences::faults::{KILL_AT, failing_at};

use super::super::clock::drive;

// One directory, Machine and succession of real Controller lifetimes per
// test. The runner schedules independent crash points, never their restarts.
macro_rules! session_cases {
    ($name:ident, $check:ident, $($case:ident => ($($arg:expr),*)),+ $(,)?) => {
        mod $name {
            $(
                #[test]
                fn $case() {
                    super::$check($($arg),*);
                }
            )+
        }
    };
}

mod beginnings;
mod births;
mod delivery_a6;
mod disabled_account;
mod held;
mod held_change;
mod prompts;
mod restored;
mod settled;
mod trash_marks;
mod unreadable;
mod widgets;

mod cancelling;
mod changes;
mod unfinished;

/// The only Provider whose sessions may move.
pub(super) const CODEX: &str = "codex";
const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const DIR: &str = "MATRIX_TEST_SESSION_MOVES_DIR";
const TO: &str = "MATRIX_TEST_SESSION_MOVES_TO";

/// A release that runs the actors of sessions.
pub(super) async fn runs(dir: &Path, machine: &Machine) -> HubController {
    serve_as(dir, machine, true, true).await
}

/// The host refuses every release that cannot read the format.
fn let_sessions_move(dir: &Path) -> PathBuf {
    let floor = dir.join(SESSIONS_FLOOR);
    let reader = crate::ledger_format::GUARD;
    let text = json!({"schema": 1, "readerSchema": reader}).to_string();
    std::fs::write(&floor, text).unwrap();
    floor
}

/// The operator's endpoint, in a release and on a host that move sessions.
pub(super) fn moves(controller: &HubController, dir: &Path) -> Arc<SessionMoves> {
    let floor = let_sessions_move(dir);
    let home = &controller.served.as_ref().unwrap().home;
    let actors = Arc::clone(home.service.sessions.as_ref().unwrap());
    let gate = SessionGate::new(floor);
    SessionMoves::new(Arc::clone(controller.state()), actors, gate)
}

/// What the run did.
pub(super) async fn run(moves: &Arc<SessionMoves>, request: Value) -> Value {
    let request = serde_json::from_value(request).unwrap();
    moves.start(request).await.unwrap();
    until("the run ends", async || {
        !moves.status()["run"]["ended"].is_null()
    })
    .await;
    moves.status()["run"].clone()
}

pub(super) async fn shifts(controller: &HubController, dir: &Path, to: &str) {
    let moves = moves(controller, dir);
    let done = run(&moves, json!({"to": to, "sessions": [MOVED]})).await;
    assert_eq!(done["moved"], json!([MOVED]), "{done}");
    assert_eq!(done["ended"], "done");
    moves.shutdown().await;
}

/// The message IDs of what waits, for a client.
pub(super) fn items(controller: &HubController) -> [Vec<String>; 2] {
    items_of(controller, MOVED)
}

pub(super) fn items_of(controller: &HubController, session: &str) -> [Vec<String>; 2] {
    let (queue, drafts) = (controller.hub())
        .queue_and_drafts(session, |_| true)
        .expect("the session is there");
    [queue, drafts].map(|rows| rows.into_iter().filter_map(|row| row.cmid).collect())
}

/// Two sessions with a transcript in the ledger, whose queues are paused. Nobody has
/// signed in to their account, so no prompt of theirs can leave.
pub(super) async fn seeded(dir: &Path, machine: &Machine) {
    seeded_with(dir, machine, &[MOVED, OTHER]).await;
}

async fn seeded_with(dir: &Path, machine: &Machine, sessions: &[&str]) {
    let controller = HubController::start(dir, machine).await;
    for id in sessions {
        let named = |meta: &mut crate::core::SessionMeta| {
            meta.provider_account_id = ACCOUNT.to_owned().try_into().unwrap();
            // Without one a named account is not complete, and nothing leaves.
            meta.provider_auth_generation = Some(1);
        };
        controller.add_changed_session(CODEX, id, named).await;
    }
    controller.end(End::Release).await;
}

/// The transcript is in the ledger, a draft is there, and with `paused` also a
/// prompt that waits.
pub(super) async fn prepared(dir: &Path, machine: &Machine, paused: bool) {
    let controller = serve(dir, machine, true).await;
    shift(&controller, dir, "home").await;
    let hub = controller.hub();
    assert!(hub.ensure_resident(MOVED, "test").await.unwrap());
    if paused {
        hub.set_paused(MOVED, true);
        controller.submit(MOVED, "waits", "waits").await;
    }
    let draft = ("a draft".to_owned(), Some("draft".to_owned()));
    let caller = RequestCaller::Person;
    hub.add_draft(MOVED, draft.0, Vec::new(), draft.1, &caller);
    // They are shown when they are stored.
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
    let there = [usize::from(paused), 1];
    until("the rows are shown", async || {
        items(&controller).map(|rows| rows.len()) == there
    })
    .await;
    controller.end(End::Release).await;
}

fn waiting() -> [Vec<String>; 2] {
    [vec!["waits".to_owned()], vec!["draft".to_owned()]]
}

/// What the main Store has in the rows that the owner of the queue writes.
fn stored(dir: &Path) -> (String, String, Option<String>) {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let query = "SELECT queue, drafts, (SELECT value FROM settings
         WHERE key='session_ledger:session:' || sessions.id) FROM sessions WHERE id=?";
    db.query_row(query, [MOVED], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })
    .unwrap()
}

/// Nothing leaves in this time, also from the timers of a start.
pub(super) async fn nothing_leaves(machine: &Machine, before: usize) {
    assert_eq!(machine.settled().await.len(), before, "something was sent");
}

/// A person takes the draft out through whoever has the session.
async fn remove_draft(controller: &HubController) {
    let id = first_draft(controller).await;
    give(controller, Rule::RemoveDraft { id }).await;
}

async fn first_draft(controller: &HubController) -> String {
    draft_of(controller, MOVED).await
}

/// Clients see a draft just after it is stored, and only then can they name it.
async fn draft_of(controller: &HubController, session: &str) -> String {
    let hub = controller.hub();
    let drafts = || hub.queue_and_drafts(session, |_| true).unwrap().1;
    until("the draft is shown", async || !drafts().is_empty()).await;
    hub.actor_item(session, &drafts()[0].id)
}

pub(super) async fn give(controller: &HubController, rule: Rule) {
    let command = ActorCommand {
        session: MOVED.into(),
        op: format!("test/{}", uuid::Uuid::new_v4()),
        rule,
        text: None,
        request: None,
        again: false,
    };
    let commands = &controller.state().session_maintenance.commands;
    let said = commands.give(command).await;
    assert!(matches!(said, Answer::Done { .. }), "{said:?}");
}

/// Why a release without the actors of sessions does not start here.
async fn refused(dir: &Path) -> String {
    let args = args(dir);
    let plugins = PluginDir::open(&args.data_dir).unwrap();
    let auth = provider_accounts::retirement::open_provider_auth(&args.data_dir).unwrap();
    let health = Arc::new(RuntimeHealth::default());
    let mut lifetime = PersistenceLifetime::default();
    lifetime.set_session_actors(false);
    let opened = open_persistence(
        &args,
        None,
        &plugins,
        (SERVICE, &auth),
        None,
        &health,
        &mut lifetime,
    );
    let error = Box::pin(opened).await.err().expect("it does not start");
    format!("{error:#}")
}

/// Its actor has the session, over restarts of every kind. A release without
/// actors does not start at all. It comes back with what the actor made of it.
#[test]
fn a_session_stays_with_its_actor_over_restarts_and_comes_back() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(!controller.hub().is_actor_session(MOVED));
        shifts(&controller, dir, "home").await;
        assert!(controller.hub().is_actor_session(MOVED));
        assert_eq!(items(&controller), waiting());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Crash).await;
    });
    let old = stored(dir);
    assert!(old.2.as_deref().is_some_and(|mark| mark.contains("moved")));
    for how in [End::Release, End::Crash] {
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            let hub = controller.hub();
            assert!(hub.is_actor_session(MOVED) && !hub.is_left_out(MOVED));
            assert!(!hub.is_actor_session(OTHER));
            assert_eq!(items(&controller), waiting());
            assert_eq!(hub.actor_view(MOVED).unwrap().queue.len(), 1);
            nothing_leaves(&machine, 0).await;
            controller.end(how).await;
        });
        assert_eq!(stored(dir), old, "nobody writes the old rows");
    }
    gone(dir);
    process(async {
        let refused = refused(dir).await;
        assert!(refused.contains("cannot read the Home ledger"), "{refused}");
        nothing_leaves(&machine, 0).await;
    });
    assert_eq!(stored(dir), old);
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        remove_draft(&controller).await;
        shifts(&controller, dir, "main").await;
        assert!(!controller.hub().is_actor_session(MOVED));
        assert_eq!(items(&controller), [waiting()[0].clone(), Vec::new()]);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Crash).await;
    });
    assert_eq!(stored(dir).2, None);
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        assert!(!hub.is_actor_session(MOVED) && !hub.is_left_out(MOVED));
        assert_eq!(items(&controller), [waiting()[0].clone(), Vec::new()]);
        // It does not go again by itself, but a person can name it.
        let moves = moves(&controller, dir);
        let done = run(&moves, json!({"to": "home", "count": 5})).await;
        assert_eq!(done["moved"], json!([]), "{done}");
        shifts(&controller, dir, "home").await;
        let already = run(&moves, json!({"to": "home", "sessions": [MOVED]})).await;
        assert_eq!(
            (&already["already"], &already["ended"]),
            (&json!(1), &json!("done"))
        );
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// A widget gives a click again under the same message ID, after a restart or when
/// the person clicks once more. No move may turn that into a second prompt.
#[test]
fn a_click_that_is_given_again_after_a_move_is_no_second_prompt() {
    async fn at_the_actor(controller: &HubController, cmid: &str) -> Admission {
        let text = (cmid.to_owned(), Vec::new());
        let (caller, cmid) = (RequestCaller::Person, Some(cmid.to_owned()));
        submit(controller.state(), &caller, MOVED, text, cmid, Place::Back).await
    }
    async fn repeats_at_the_actor(controller: &HubController) {
        for cmid in ["waits", "click"] {
            assert_eq!(at_the_actor(controller, cmid).await, Admission::Repeated);
        }
    }
    fn repeats_in_the_hub(controller: &HubController) {
        for cmid in ["waits", "click"] {
            let (text, id) = (cmid.to_owned(), Some(cmid.to_owned()));
            let caller = RequestCaller::Person;
            let said = (controller.hub()).submit(MOVED, text, Vec::new(), id, &caller);
            assert_eq!(said, PromptAdmission::Duplicate, "{cmid}");
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        shifts(&controller, dir, "home").await;
        assert_eq!(
            at_the_actor(&controller, "click").await,
            Admission::Accepted
        );
        repeats_at_the_actor(&controller).await;
        assert_eq!(items(&controller)[0], ["waits", "click"]);
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        repeats_at_the_actor(&controller).await;
        // The person takes it out. It is still no new one.
        let hub = controller.hub();
        let (queue, _) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
        let id = hub.actor_item(MOVED, &queue[1].id);
        give(&controller, Rule::RemoveQueued { id }).await;
        repeats_at_the_actor(&controller).await;
        shifts(&controller, dir, "main").await;
        repeats_in_the_hub(&controller);
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(
            controller
                .hub()
                .ensure_resident(MOVED, "test")
                .await
                .unwrap()
        );
        repeats_in_the_hub(&controller);
        shifts(&controller, dir, "home").await;
        repeats_at_the_actor(&controller).await;
        assert_eq!(items(&controller), waiting());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// The process that a kill ends.
#[test]
#[ignore = "the child process of the test below"]
fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let to = std::env::var(TO).expect(TO);
    let machine = Machine::default();
    process(async {
        let controller = runs(&dir, &machine).await;
        shifts(&controller, &dir, &to).await;
        unreachable!("the kill comes first");
    });
}

fn killed(dir: &Path, to: &str, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(TO, to)
        .env(KILL_AT, point)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{to}, {point}: {status}");
}

/// Overlap quiet periods only across independent directories and Machines.
/// Each case owns a succession of runtimes, so keep at most two cases active.
fn in_pairs<T: Send>(cases: impl IntoIterator<Item = T>, run: impl Fn(T) + Sync) {
    let mut cases = cases.into_iter();
    while let Some(first) = cases.next() {
        let Some(second) = cases.next() else {
            run(first);
            break;
        };
        std::thread::scope(|scope| {
            scope.spawn(|| run(first));
            run(second);
        });
    }
}

// Whatever step a kill hits, one side has the session with everything in it,
// nothing is sent, and the same move works afterwards.
mod a_kill_at_any_step_of_a_move_leaves_a_whole_session {
    #[test]
    fn after_the_session_mark() {
        super::check_move("home", "after the session mark", false);
    }

    #[test]
    fn after_the_session_commit() {
        super::check_move("home", "after the session commit", true);
    }

    #[test]
    fn after_the_session_export() {
        super::check_move("main", "after the session export", true);
    }

    #[test]
    fn after_the_return_mark() {
        super::check_move("main", "after the return mark", true);
    }

    #[test]
    fn after_the_return_commit() {
        super::check_move("main", "after the return commit", false);
    }
}

fn check_move(to: &str, point: &str, actor: bool) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    if to == "main" {
        process(async {
            let controller = runs(dir, &machine).await;
            shifts(&controller, dir, "home").await;
            controller.end(End::Release).await;
        });
    }
    gone(dir);
    killed(dir, to, point);
    for start in 0..2 {
        gone(dir);
        observed_process(async {
            let controller = runs(dir, &machine).await;
            let hub = controller.hub();
            let case = format!("{to}, {point}, start {start}");
            assert_eq!(hub.is_actor_session(MOVED), actor, "{case}");
            assert!(!hub.is_left_out(MOVED), "{case}");
            assert_eq!(items(&controller), waiting(), "{case}");
            drive(nothing_leaves(&machine, 0)).await;
            assert!(
                machine.after_actor_drive().await.is_empty(),
                "{case}: late send"
            );
            controller.end(End::Crash).await;
        });
    }
    gone(dir);
    observed_process(async {
        let controller = runs(dir, &machine).await;
        let other = if actor { "main" } else { "home" };
        shifts(&controller, dir, other).await;
        assert_eq!(items(&controller), waiting());
        drive(nothing_leaves(&machine, 0)).await;
        assert!(
            machine.after_actor_drive().await.is_empty(),
            "sent after move"
        );
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// Ask for the draft as a client does. Whether it has moved.
async fn move_draft(controller: &HubController, from: &str, to: &str) -> bool {
    let state = controller.state();
    let draft = Draft {
        from: from.to_owned(),
        draft: draft_of(controller, from).await,
        to: to.to_owned(),
        caller: RequestCaller::Person,
    };
    let returns = state.session_maintenance.returns.get().unwrap();
    returns.move_draft(state, draft).await.unwrap()
}

/// Only the Hub moves a draft between an actor's session and one of its own. The
/// session comes back for it, after the operation that has it, also over a kill.
#[test]
fn a_draft_waits_for_the_end_of_an_operation_and_then_moves_in_the_hub() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, false));
    let here = [Vec::new(), vec!["draft".to_owned()]];
    let nothing: [Vec<String>; 2] = Default::default();
    process(async {
        let controller = runs(dir, &machine).await;
        shifts(&controller, dir, "home").await;
        let reserve = Rule::Reserve {
            operation: "an operation".to_owned(),
            changing: false,
            orchestrated: false,
            system: false,
            background: false,
        };
        give(&controller, reserve).await;
        assert!(!move_draft(&controller, MOVED, OTHER).await);
        // The second time is no second draft.
        assert!(!move_draft(&controller, MOVED, OTHER).await);
        assert_eq!(items(&controller)[1], here[1]);
        // A new agent has to wait too, and nothing is stored for it.
        let state = controller.state();
        let returns = state.session_maintenance.returns.get().unwrap();
        let refused = returns.bring_back(state, MOVED).await.unwrap_err();
        assert!(refused.contains("Nothing was changed"), "{refused}");
        assert!(controller.hub().is_actor_session(MOVED));
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let returns = &controller.state().session_maintenance.returns;
        assert_eq!(returns.waiting().len(), 1);
        nothing_leaves(&machine, 0).await;
        assert!(controller.hub().is_actor_session(MOVED));
        assert_eq!(items_of(&controller, OTHER), nothing);
        let release = Rule::Release {
            operation: "an operation".to_owned(),
            to: Release::GiveUp,
        };
        give(&controller, release).await;
        until("the draft moves", async || {
            items_of(&controller, OTHER) == here
        })
        .await;
        until("nothing waits", async || returns.waiting().is_empty()).await;
        assert!(!controller.hub().is_actor_session(MOVED));
        assert_eq!(items(&controller), nothing);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        assert_eq!(items_of(&controller, OTHER), here);
        shifts(&controller, dir, "home").await;
        let state = controller.state();
        let returns = state.session_maintenance.returns.get().unwrap();
        returns.bring_back(state, MOVED).await.unwrap();
        assert!(!controller.hub().is_actor_session(MOVED));
        // Without an operation a draft moves at once, and the other way too.
        shifts(&controller, dir, "home").await;
        assert!(move_draft(&controller, OTHER, MOVED).await);
        assert!(!controller.hub().is_actor_session(MOVED));
        // It is stored now. The Hub shows it when it has heard so.
        until("the draft is shown", async || items(&controller) == here).await;
        assert_eq!(items(&controller), here);
        assert_eq!(items_of(&controller, OTHER), nothing);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// A stop ends a counted run after the session that moves, and so does the count.
#[test]
fn a_counted_run_takes_so_many_and_stops() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        let with_actors = || {
            let all = [MOVED, OTHER].into_iter();
            all.filter(|id| hub.is_actor_session(id)).count()
        };
        // Their transcripts have not moved, so both stay, for that reason.
        let moves = moves(&controller, dir);
        let done = run(&moves, json!({"to": "home", "count": 1})).await;
        assert_eq!(done["moved"], json!([]), "{done}");
        assert_eq!(done["stays"]["transcript"], 2, "{done}");
        shift(&controller, dir, "home").await;
        shift_of(&controller, dir, "home", OTHER).await;
        let done = run(&moves, json!({"to": "home", "count": 1})).await;
        assert_eq!((with_actors(), &done["ended"]), (1, &json!("done")));
        // Back and forth: the one that came back is not taken by a count.
        let first = done["moved"][0].as_str().unwrap().to_owned();
        let back = run(&moves, json!({"to": "main", "count": 1})).await;
        assert_eq!(back["moved"], json!([first]), "{back}");
        let done = run(&moves, json!({"to": "home", "count": 5})).await;
        assert_ne!(done["moved"], json!([first]));
        assert_eq!(
            (with_actors(), done["moved"].as_array().unwrap().len()),
            (1, 1)
        );
        // Both by name, but somebody stops it after the first one.
        run(&moves, json!({"to": "main", "count": 1})).await;
        let request = json!({"to": "home", "sessions": [MOVED, OTHER]});
        moves
            .start(serde_json::from_value(request).unwrap())
            .await
            .unwrap();
        until("the first one moves", async || with_actors() == 1).await;
        moves.stop();
        until("the run ends", async || {
            !moves.status()["run"]["ended"].is_null()
        })
        .await;
        assert_eq!(
            (with_actors(), &moves.status()["run"]["ended"]),
            (1, &json!("stopped"))
        );
        nothing_leaves(&machine, 0).await;
        moves.shutdown().await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// No step takes a second connection of the main Store while it holds one.
#[test]
fn one_free_connection_is_enough_for_a_move_a_command_and_the_way_back() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        let taken = leave_one_connection(&controller.store()).await;
        shifts(&controller, dir, "home").await;
        assert!(move_draft(&controller, MOVED, OTHER).await);
        assert!(!controller.hub().is_actor_session(MOVED));
        assert!(move_draft(&controller, OTHER, MOVED).await);
        shifts(&controller, dir, "home").await;
        remove_draft(&controller).await;
        shifts(&controller, dir, "main").await;
        assert_eq!(items(&controller), [waiting()[0].clone(), Vec::new()]);
        drop(taken);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// A draft comes due while the session is in the Trash. Nothing leaves then, after
/// a crash, after the restore or after the return, until a person sends it.
#[test]
fn a_session_in_the_trash_moves_restarts_and_comes_back_without_a_send() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, false));
    let kept = [Vec::new(), vec!["draft".to_owned(), "later".to_owned()]];
    let scheduled = |controller: &HubController| {
        let hub = controller.hub();
        let (_, drafts) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
        drafts.iter().any(|draft| draft.schedule.is_some())
    };
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        let due = crate::server::automations::now_ms() + 5_000;
        hub.schedule_draft(
            MOVED,
            None,
            Some("later".into()),
            "later".into(),
            Vec::new(),
            due,
            Delivery::Back,
            &RequestCaller::Person,
        );
        let gone = [MOVED.to_owned()];
        session_trash::trash(controller.state(), &owner(), &[], &gone)
            .await
            .unwrap();
        assert!(trash_marks::deliberate(&controller));
        shifts(&controller, dir, "home").await;
        assert!(trash_marks::deliberate(&controller));
        assert!(hub.is_actor_session(MOVED) && hub.session_is_trashed(MOVED));
        assert!(scheduled(&controller));
        controller.end(End::Crash).await;
        // It comes due while no Controller runs.
        let left = u64::try_from(due - crate::server::automations::now_ms()).unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(left)).await;
    });
    for restored in [false, true] {
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            let hub = controller.hub();
            assert!(hub.is_actor_session(MOVED) && hub.session_is_trashed(MOVED));
            assert!(trash_marks::deliberate(&controller));
            until("it is kept", async || !scheduled(&controller)).await;
            assert_eq!(items(&controller), kept);
            nothing_leaves(&machine, 0).await;
            if restored {
                let back = [MOVED.to_owned()];
                session_trash::restore(controller.state(), &owner(), &[], &back).unwrap();
                assert!(!hub.session_is_trashed(MOVED));
                assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
                nothing_leaves(&machine, 0).await;
            }
            controller.end(End::Crash).await;
        });
    }
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        assert!(hub.is_actor_session(MOVED) && !hub.session_is_trashed(MOVED));
        nothing_leaves(&machine, 0).await;
        // The way back in the Trash as well.
        let gone = [MOVED.to_owned()];
        session_trash::trash(controller.state(), &owner(), &[], &gone)
            .await
            .unwrap();
        shifts(&controller, dir, "main").await;
        assert!(!hub.is_actor_session(MOVED) && hub.session_is_trashed(MOVED));
        assert!(trash_marks::deliberate(&controller));
        assert_eq!(items(&controller), kept);
        assert!(!scheduled(&controller));
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// A session that cannot come back is deleted on neither side, and a later round
/// of the Trash deletes it after its return.
#[test]
fn a_deletion_waits_until_the_session_is_back() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        let (state, hub) = (controller.state(), controller.hub());
        shifts(&controller, dir, "home").await;
        // The message that holds the queue is still on its way.
        let store = controller.store();
        let sender = owner().user_id;
        let sent = store.admit_agent_operation(&sender, MOVED, "send:hold", "hash");
        sent.await.unwrap();
        let operation = "hold".to_owned();
        give(&controller, Rule::HoldDelivery { operation }).await;
        let gone = [MOVED.to_owned()];
        let trashed = session_trash::trash(state, &owner(), &[], &gone).await;
        trashed.unwrap();
        session_trash::delete_now(state, MOVED).unwrap();
        until("the deletion is refused", async || {
            (deleting::waiting(state).iter())
                .any(|(id, waiting)| id == MOVED && waiting.reason.is_some())
        })
        .await;
        let (_, waits) = deleting::waiting(state).remove(0);
        assert!(waits.reason.unwrap().contains("delivery_hold"));
        assert!(hub.is_actor_session(MOVED) && hub.session_info(MOVED).is_some());
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        controller.end(End::Crash).await;
    });
    assert!(stored(dir).2.is_some());
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let (state, hub) = (controller.state(), controller.hub());
        assert!(hub.is_actor_session(MOVED));
        assert_eq!(deleting::waiting(state).len(), 1);
        // Its time in the Trash is not over, but somebody asked for it.
        let answer = serde_json::json!({"status": "unknown"});
        let (store, sender) = (controller.store(), owner().user_id);
        let over = store.finish_agent_operation(&sender, MOVED, "send:hold", &answer);
        over.await.unwrap();
        until("it is deleted", async || {
            session_trash::retention_pass(state, 0).await;
            hub.session_info(MOVED).is_none()
        })
        .await;
        assert!(!hub.is_actor_session(MOVED));
        assert!(deleting::waiting(state).is_empty());
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        assert!(hub.session_info(MOVED).is_none() && !hub.is_actor_session(MOVED));
        assert!(hub.session_info(OTHER).is_some());
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// Change what the ledger has of the actor, and get what was there.
fn change_actor(dir: &Path, state_of: &[u8]) -> Vec<u8> {
    let db = Connection::open(state(dir).join("home.sqlite3")).unwrap();
    let actor = format!("session:{MOVED}");
    let read = "SELECT state FROM actors WHERE actor=?";
    let before = db.query_row(read, [&actor], |row| row.get(0)).unwrap();
    let write = "UPDATE actors SET state=? WHERE actor=?";
    assert_eq!(db.execute(write, (state_of, &actor)).unwrap(), 1);
    before
}

/// An actor that cannot be read takes only its own session with it.
#[test]
fn a_session_whose_actor_cannot_be_read_is_unavailable_and_the_others_work() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(async {
        seeded_with(dir, &machine, &[MOVED]).await;
        // This one needs no account, so its prompt can leave.
        let controller = HubController::start(dir, &machine).await;
        controller.add_session_of(PROVIDER, OTHER).await;
        controller.end(End::Release).await;
    });
    process(prepared(dir, &machine, false));
    process(async {
        let controller = runs(dir, &machine).await;
        shifts(&controller, dir, "home").await;
        controller.end(End::Release).await;
    });
    gone(dir);
    let (old, readable) = (stored(dir), change_actor(dir, b"{"));
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        let reason = hub.left_out_reason(MOVED).unwrap();
        assert!(reason.contains("cannot be read"), "{reason}");
        assert!(hub.is_left_out(MOVED) && !hub.is_absent(MOVED));
        // People see it once, with the reason.
        let shown = hub.session_list_for_client(|_| true).into_iter();
        let why = (shown.filter(|meta| meta.id == MOVED)).map(|meta| meta.history_unavailable);
        assert_eq!(why.collect::<Vec<_>>(), [Some(reason)]);
        controller.submit(MOVED, "refused", "refused").await;
        controller.submit(OTHER, "other", "other").await;
        let sent = machine.wait_for(1).await;
        assert!(sent, "{}", controller.explain().await);
        let sent = machine.settled().await;
        assert_eq!((sent.len(), sent[0].session.as_str()), (1, OTHER));
        machine.finish(OTHER);
        controller.end(End::Release).await;
    });
    gone(dir);
    assert_eq!(stored(dir), old, "nobody writes the old rows");
    change_actor(dir, &readable);
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(controller.hub().is_actor_session(MOVED));
        assert_eq!(items(&controller)[1], waiting()[1]);
        nothing_leaves(&machine, 1).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

const ASKS_TO_PAUSE: &str = "session_ledger:pause_actor:";

/// As `held-session --keep actor` leaves it behind. The numbers of these tests are
/// times long ago, as of a session that was held for months.
fn ask_to_pause(dir: &Path, request: &str) {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let write = "INSERT INTO settings(key,value) VALUES(?,?)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value";
    let key = format!("{ASKS_TO_PAUSE}{MOVED}");
    db.execute(write, (key, request)).unwrap();
}

fn asks_to_pause(dir: &Path) -> bool {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let query = "SELECT count(*) FROM settings WHERE key=?";
    let key = format!("{ASKS_TO_PAUSE}{MOVED}");
    let there: i64 = db.query_row(query, [key], |row| row.get(0)).unwrap();
    there == 1
}

fn is_paused(controller: &HubController) -> bool {
    controller.hub().actor_view(MOVED).unwrap().paused
}

/// A person left a held session to its actor. It pauses once for that, also when
/// the Controller is killed before the main Store hears of it.
#[test]
fn an_actor_pauses_before_anything_else_and_once_for_each_request() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        shifts(&controller, dir, "home").await;
        give(&controller, Rule::Pause { on: false }).await;
        assert!(!is_paused(&controller));
        controller.end(End::Crash).await;
    });
    gone(dir);
    let paused = |then: bool| {
        process(async {
            let controller = runs(dir, &machine).await;
            assert_eq!(items(&controller), waiting());
            assert_eq!(is_paused(&controller), then);
            assert!(!controller.hub().is_left_out(MOVED));
            assert!(!asks_to_pause(dir));
            nothing_leaves(&machine, 0).await;
            controller.end(End::Crash).await;
        });
        gone(dir);
    };
    ask_to_pause(dir, "7");
    paused(true);
    // A person resumed, and the request is still there: the kill came before the
    // main Store had the answer.
    process(async {
        let controller = runs(dir, &machine).await;
        give(&controller, Rule::PersonResumes).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    ask_to_pause(dir, "7");
    paused(false);
    ask_to_pause(dir, "8");
    paused(true);
}

/// Without the pause in the ledger the session stays away from everybody, and
/// without the list of requests every session of an actor does.
#[test]
fn a_session_whose_actor_cannot_pause_is_unavailable_and_asks_again() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        shifts(&controller, dir, "home").await;
        give(&controller, Rule::Pause { on: false }).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    ask_to_pause(dir, "7");
    let unavailable = |why: &str, fails_at: &'static str| {
        process(async {
            let controller = failing_at(fails_at, runs(dir, &machine)).await;
            let reason = controller.hub().left_out_reason(MOVED).unwrap();
            assert!(reason.contains(why), "{reason}");
            assert!(asks_to_pause(dir));
            nothing_leaves(&machine, 0).await;
            controller.end(End::Crash).await;
        });
        gone(dir);
    };
    let readable = change_actor(dir, b"{");
    unavailable("could not pause", "");
    change_actor(dir, &readable);
    unavailable("not running", "before the pauses are read");
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(is_paused(&controller) && !asks_to_pause(dir));
        assert_eq!(items(&controller), waiting());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// The wish for a new release belongs to the Hub, so a move and a restart leave
/// it, and the idle session takes the release.
#[test]
fn a_session_with_its_actor_still_gets_the_release_that_it_waits_for() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, false));
    let repin = |controller: &HubController| {
        let hub = controller.hub();
        let meta = hub.session_info(MOVED).unwrap().meta;
        let behavior = crate::provider_behavior::legacy_behavior(CODEX);
        // Its login is good for the new release, as the update pass has checked.
        let carry = NamedReleaseCarry {
            session_id: MOVED.to_owned(),
            auth_generation: 1,
            version: "new".to_owned(),
            digest: "new-digest".to_owned(),
        };
        hub.repin_dormant_provider(&meta, "new", "new-digest", &behavior, Some(&carry))
    };
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        shifts(&controller, dir, "home").await;
        hub.set_provider_update_when_idle(MOVED, true);
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        assert!(hub.is_actor_session(MOVED) && hub.provider_update_when_idle(MOVED));
        repin(&controller).unwrap();
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        let meta = hub.session_info(MOVED).unwrap().meta;
        assert!(hub.is_actor_session(MOVED));
        assert_eq!(meta.provider_generation_digest, "new-digest");
        assert_eq!(items(&controller)[1], waiting()[1]);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// Where [`the_rehearsal_reads_a_transcript_from_the_copied_ledger`] leaves its
/// Store, to try the script that copies one.
const MADE_UP: &str = "MATRIX_REHEARSAL_MADE_UP";

/// One session has its transcript in the ledger and the other one in the main
/// Store. Both go out and in on a copy, and a start finds both at their actors.
/// The folders are in the ledger, as on every host now.
#[test]
fn the_rehearsal_reads_a_transcript_from_the_copied_ledger() {
    let directory = tempfile::tempdir().unwrap();
    let kept = std::env::var_os(MADE_UP).map(PathBuf::from);
    let dir = kept.as_deref().unwrap_or(directory.path());
    let machine = Machine::default();
    process(seeded(dir, &machine));
    let filed = "INSERT INTO session_folders(id,name,position,created_at_ms,updated_at_ms)
            VALUES('folder-1','a folder',1,1,1);
        UPDATE sessions SET folder_id='folder-1';";
    let main = Connection::open(dir.join("matrix.sqlite")).unwrap();
    main.execute_batch(filed).unwrap();
    drop(main);
    process(prepared(dir, &machine, true));
    gone(dir);
    process(async {
        let controller = serve(dir, &machine, true).await;
        let home = &controller.served.as_ref().unwrap().home;
        let moved = move_all_to(&controller.store(), home, dir).await;
        moved.unwrap();
        controller.end(End::Release).await;
    });
    gone(dir);
    if kept.is_some() {
        return;
    }
    let copy = tempfile::tempdir().unwrap();
    let ledger = copy.path().join("ledger");
    // A file that is no Store: the report still says so.
    std::fs::write(copy.path().join("main.sqlite"), "no Store").unwrap();
    let refused = process(rehearse_copy(copy.path()));
    let refused = serde_json::to_value(&refused).unwrap();
    assert_eq!(refused["failed"], json!({"open_copy": 1}));
    std::fs::remove_file(copy.path().join("main.sqlite")).unwrap();
    std::fs::create_dir(&ledger).unwrap();
    let copied = |from: &Path, to: &Path| {
        let db = Connection::open(from).unwrap();
        db.execute("VACUUM INTO ?", [to.to_str().unwrap()]).unwrap();
    };
    let main = copy.path().join("main.sqlite");
    copied(&dir.join("matrix.sqlite"), &main);
    let without = process(rehearse_copy(copy.path()));
    assert_eq!(without.left_out_without_ledger, 1);
    assert_eq!((without.sessions, without.moved_and_returned), (2, 1));
    assert!(without.is_good(), "{without:?}");
    std::fs::remove_file(&main).unwrap();
    copied(&dir.join("matrix.sqlite"), &main);
    let home = state(dir);
    copied(&home.join("home.sqlite3"), &ledger.join("home.sqlite3"));
    let report = process(rehearse_copy(copy.path()));
    assert_eq!((report.sessions, report.moved_and_returned), (2, 2));
    assert_eq!(report.transcript_in_ledger, 1);
    assert_eq!(report.left_out_without_ledger, 0);
    assert!(report.is_good(), "{report:?}");
}
