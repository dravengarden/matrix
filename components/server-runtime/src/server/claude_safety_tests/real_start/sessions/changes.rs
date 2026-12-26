//! A new agent goes on with the work of a session while both are with their actors,
//! and somebody takes that back. The first message leaves once or not at all, and
//! every other message is in one place, whatever step a kill hits.
use axum::Extension;
use axum::extract::{Json, Path as AtPath, State};
use tokio::sync::Semaphore;

use super::beginnings::{account, can_create, can_create_when, created, person, switch};
use super::cancelling::{handed_over, person_of, save, seen, take_back, with_actors};
use super::*;
use crate::core::Status;
use crate::server::claude_safety_tests::login::MACHINE;
use crate::server::session_context;
use crate::session_context::{NextAgent, read};

const ACTION: &str = "MATRIX_TEST_SESSION_CHANGE";
pub(super) const FIRST: &str = "context-op";

/// The work goes on with a new agent of Codex. A person has chosen that.
pub(super) async fn chosen(controller: &HubController, revision: u64) {
    let next = json!({
        "provider": CODEX, "provider_account_id": account(controller).await.unwrap(),
        "machine_id": MACHINE, "cwd": "matrix",
    });
    let next: NextAgent = serde_json::from_value(next).unwrap();
    let hub = controller.hub();
    assert!(hub.ensure_resident(MOVED, "test").await.unwrap());
    save(controller, MOVED, |context| {
        context.revision = revision;
        context.next_agent = Some(next);
    })
    .await;
}

/// `POST /api/sessions/{id}/context/send`.
pub(super) async fn sends(controller: &HubController, operation: &str, more: Value) -> Value {
    let revision = read(&controller.hub(), MOVED).unwrap().revision;
    let mut request = json!({"revision": revision, "operation": operation, "text": "go on"});
    let fields = request.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    let request = serde_json::from_value(request).unwrap();
    let state = State(Arc::clone(controller.state()));
    let answer = session_context::send(
        state,
        Extension(person(controller)),
        AtPath(MOVED.into()),
        Json(request),
    );
    let answer = answer.await;
    let body = axum::body::to_bytes(answer.into_body(), 1 << 20).await;
    let mut body: Value = serde_json::from_slice(&body.unwrap()).unwrap();
    if let Some(fields) = body.as_object_mut() {
        fields.remove("session");
    }
    body
}

/// The same with a failure at `point`. The endpoint has a task of its own, where no
/// test can make anything fail.
pub(super) async fn sends_with(controller: &HubController, point: &'static str) -> Value {
    let request = json!({"revision": 1, "operation": "op", "text": "go on"});
    let request = serde_json::from_value(request).unwrap();
    let state = Arc::clone(controller.state());
    let sent = session_context::deliver(state, person(controller), MOVED.into(), request);
    let receipt = failing_at(point, Box::pin(sent)).await.unwrap();
    serde_json::to_value(receipt).unwrap()
}

pub(super) fn first(machine: &Machine) -> usize {
    let delivered = machine.delivered();
    delivered.iter().filter(|prompt| prompt.id == FIRST).count()
}

pub(super) fn state_of(controller: &HubController, id: &str) -> Option<String> {
    let context = read(&controller.hub(), id).unwrap();
    context.delivery.map(|delivery| delivery.state)
}

/// No session is held, and none waits for the end of a change. That would block its
/// purge for ever.
pub(super) fn nothing_is_open(controller: &HubController, case: &str) {
    let actors = controller.state().session_maintenance.commands.actors();
    let changes = Arc::clone(actors.unwrap()).changes();
    assert_eq!(changes.held().unwrap(), [], "{case}");
    assert_eq!(changes.open().unwrap(), [], "{case}");
}

/// Nothing holds the session, so a person can write there.
pub(super) async fn is_free(controller: &HubController, session: &str) {
    let (person, cmid) = (RequestCaller::Person, Some("later".to_owned()));
    let text = ("later".to_owned(), Vec::new());
    let given = submit(
        controller.state(),
        &person,
        session,
        text,
        cmid,
        Place::Back,
    );
    assert_eq!(given.await, Admission::Accepted, "{session}");
}

/// One session with a paused prompt and a draft, at its actor if `there`.
pub(super) async fn begins(dir: &Path, machine: &Machine, there: bool) {
    let controller = runs(dir, machine).await;
    if there {
        shifts(&controller, dir, "home").await;
    }
    can_create(&controller, true).await;
    switch(&controller, dir, there).await;
    chosen(&controller, 1).await;
    controller.end(End::Release).await;
}

pub(super) fn new_one() -> (tempfile::TempDir, Machine) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    process(seeded(directory.path(), &machine));
    process(prepared(directory.path(), &machine, true));
    (directory, machine)
}

#[test]
fn a_new_agent_gets_the_same_from_an_actor_as_from_the_hub() {
    let mut ends = Vec::new();
    for there in [false, true] {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, there));
        gone(dir);
        let mut end = process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            let hub = controller.hub();
            let receipt = sends(&controller, "op", json!({})).await;
            assert_eq!(receipt["state"], "accepted", "{there}: {receipt}");
            let id = receipt["session_id"].as_str().unwrap().to_owned();
            assert_eq!(created(dir), std::slice::from_ref(&id));
            assert_eq!(hub.is_actor_session(&id), there);
            assert_eq!(hub.is_actor_session(MOVED), there);
            // The same request again has the same receipt.
            let revision = read(&hub, MOVED).unwrap().revision;
            let again = sends(&controller, "op", json!({"revision": 1})).await;
            assert_eq!(again["session_id"], json!(id), "{again}");
            assert_eq!(read(&hub, MOVED).unwrap().revision, revision);
            until("the message arrives", async || first(&machine) == 1).await;
            nothing_leaves(&machine, 1).await;
            taken(&machine, &id).await;
            let rows = [MOVED, &id].map(|id| items_of(&controller, id));
            let target = read(&hub, &id).unwrap();
            let title = |id: &str| hub.session_info(id).unwrap().meta.title;
            assert_eq!(title(&id), title(MOVED));
            let end = json!({
                "rows": rows, "trashed": hub.session_is_trashed(MOVED),
                "kept": receipt["source_kept"], "sent": first(&machine),
                "from": hub.session_info(&id).unwrap().meta.continued_from,
                "carried": target.carried_queue_ids.len(), "applied": target.applied_revision,
                "settings": hub.config_preferences(&id),
            });
            controller.end(End::Crash).await;
            (id, end)
        });
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            let rows = [MOVED, &end.0].map(|id| items_of(&controller, id));
            assert_eq!(json!(rows), end.1["rows"], "{there}");
            nothing_leaves(&machine, 1).await;
            controller.end(End::Release).await;
        });
        gone(dir);
        ends.push(end.1.take());
    }
    assert_eq!(ends[0], ends[1]);
    let drafts = json!([[[], []], [[], ["draft", "waits"]]]);
    assert_eq!(ends[1]["rows"], drafts, "a paused prompt is a draft then");
}

/// A queued prompt becomes the message, and the queue goes along behind it.
#[test]
fn a_queued_prompt_that_starts_the_new_agent_is_not_there_twice() {
    for there in [false, true] {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, there));
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            let hub = controller.hub();
            let (queue, _) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
            let row = json!({"text": "", "consume_queued_id": queue[0].id});
            let receipt = sends(&controller, "op", row).await;
            assert_eq!(receipt["state"], "accepted", "{there}: {receipt}");
            let id = receipt["session_id"].as_str().unwrap();
            until("the message arrives", async || first(&machine) == 1).await;
            let rows = [MOVED, id].map(|id| items_of(&controller, id));
            assert_eq!(json!(rows), json!([[[], []], [[], ["draft"]]]), "{there}");
            nothing_leaves(&machine, 1).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// The workspace of the new agent takes long, so the message comes while the session is
/// still starting. It leaves when the workspace is there, once, and nothing else does.
#[test]
fn the_first_message_waits_for_the_workspace_and_leaves_alike_in_the_hub() {
    for there in [false, true] {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, there));
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            let ready = Arc::new(Semaphore::new(0));
            can_create_when(&controller, true, Arc::clone(&ready)).await;
            let receipt = sends(&controller, "op", json!({})).await;
            assert_eq!(receipt["state"], "accepted", "{there}: {receipt}");
            let id = receipt["session_id"].as_str().unwrap();
            let hub = controller.hub();
            assert_eq!(hub.is_actor_session(id), there);
            nothing_leaves(&machine, 0).await;
            assert_eq!(hub.status(id), Some(Status::Starting), "{there}");
            assert_eq!(items_of(&controller, id)[0], [FIRST], "{there}");
            ready.add_permits(1);
            until("the message arrives", async || first(&machine) == 1).await;
            nothing_leaves(&machine, 1).await;
            let rows = [MOVED, id].map(|id| items_of(&controller, id));
            let left = json!([[[], []], [[], ["draft", "waits"]]]);
            assert_eq!(json!(rows), left, "{there}");
            assert_eq!(machine.asked_to_start().len(), 1, "{there}: one start");
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// A message that waits for its workspace has not left. The Machine comes back without
/// a worker for it, and it stays in the queue, is no draft, and leaves once.
#[test]
fn a_message_that_waits_for_its_workspace_is_not_taken_for_a_lost_one() {
    for there in [false, true] {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, there));
        gone(dir);
        process(async {
            let mut controller = runs(dir, &machine).await;
            let ready = Arc::new(Semaphore::new(0));
            can_create_when(&controller, true, Arc::clone(&ready)).await;
            let receipt = sends(&controller, "op", json!({})).await;
            let id = receipt["session_id"].as_str().unwrap();
            assert_eq!(controller.hub().is_actor_session(id), there);
            let waiting = items_of(&controller, id);
            assert_eq!(waiting[0], [FIRST], "{there}");
            controller.reconnect(&machine).await;
            controller.settle_handoffs(false).await;
            // The actors look for lost prompts every five seconds.
            nothing_leaves(&machine, 0).await;
            tokio::time::sleep(Duration::from_secs(6)).await;
            assert_eq!(items_of(&controller, id), waiting, "{there}");
            ready.add_permits(1);
            until("the message arrives", async || first(&machine) == 1).await;
            nothing_leaves(&machine, 1).await;
            assert_eq!(json!(items_of(&controller, id)), json!([[], waiting[1]]));
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// With the switch off, or when no session can begin at an actor, the old session
/// comes back to the Hub, as before.
#[test]
fn a_new_agent_that_cannot_begin_at_an_actor_begins_in_the_hub() {
    let (directory, machine) = new_one();
    let dir = directory.path();
    process(begins(dir, &machine, true));
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        can_create(&controller, true).await;
        switch(&controller, dir, false).await;
        let receipt = sends(&controller, "op", json!({})).await;
        assert_eq!(receipt["state"], "accepted", "{receipt}");
        let id = receipt["session_id"].as_str().unwrap();
        let hub = controller.hub();
        assert!(!hub.is_actor_session(id) && !hub.is_actor_session(MOVED));
        until("the message arrives", async || first(&machine) == 1).await;
        let rows = [MOVED, id].map(|id| items_of(&controller, id));
        assert_eq!(json!(rows), json!([[[], []], [[], ["draft", "waits"]]]));
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// Nothing is left of an attempt that fails, and the next one works.
#[test]
fn a_change_that_fails_leaves_the_session_as_it_was() {
    let cases = [
        "before hold",
        "after a session is held",
        "after the plan of a birth",
        "after the new session is prepared",
        "before take",
    ];
    in_pairs(cases, |point| {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, true));
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            let receipt = sends_with(&controller, point).await;
            assert_eq!(receipt["state"], "failed", "{point}: {receipt}");
            assert_eq!(items(&controller), waiting(), "{point}");
            nothing_leaves(&machine, 0).await;
            chosen(&controller, 9).await;
            let receipt = sends(&controller, "again", json!({})).await;
            assert_eq!(receipt["state"], "accepted", "{point}: {receipt}");
            assert_eq!(items(&controller), [Vec::<String>::new(), Vec::new()]);
            until("the message arrives", async || {
                machine.delivered().len() == 1
            })
            .await;
            nothing_leaves(&machine, 1).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    });
}

/// The ledger has it, and nobody heard of that.
#[test]
fn an_answer_of_the_ledger_that_is_lost_changes_nothing() {
    for point in ["after hold", "after take"] {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, true));
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            let receipt = sends_with(&controller, point).await;
            assert_eq!(receipt["state"], "accepted", "{point}: {receipt}");
            let id = receipt["session_id"].as_str().unwrap();
            until("the message arrives", async || first(&machine) == 1).await;
            let rows = [MOVED, id].map(|id| items_of(&controller, id));
            assert_eq!(json!(rows), json!([[[], []], [[], ["draft", "waits"]]]));
            nothing_leaves(&machine, 1).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// Two clients at once, with the same request and with two different ones.
#[test]
fn of_two_requests_at_once_one_begins_a_new_agent() {
    for (there, second) in [(false, "op"), (true, "op"), (true, "other")] {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, there));
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            let one = Box::pin(sends(&controller, "op", json!({})));
            let two = Box::pin(sends(&controller, second, json!({})));
            let (one, two) = tokio::join!(one, two);
            let case = format!("{there}, {second}: {one} {two}");
            // Each has a task of its own, so the second one may be there first.
            let accepted = [&one, &two]
                .into_iter()
                .filter(|it| it["state"] == "accepted");
            let accepted: Vec<_> = accepted.collect();
            assert_eq!(accepted.len(), if second == "op" { 2 } else { 1 }, "{case}");
            for receipt in accepted {
                let id = receipt["session_id"].as_str().unwrap();
                assert_eq!(created(dir), [id], "{case}");
            }
            until("the message arrives", async || {
                machine.delivered().len() == 1
            })
            .await;
            nothing_leaves(&machine, 1).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

#[test]
#[ignore = "the child process of the tests below"]
fn changes() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let machine = Machine::default();
    process(async {
        let controller = runs(&dir, &machine).await;
        if std::env::var(ACTION).as_deref() == Ok("back") {
            let answer = take_back(&controller).await;
            unreachable!("the kill comes first: {answer:?}");
        }
        can_create(&controller, true).await;
        let answer = sends(&controller, "op", json!({})).await;
        unreachable!("the kill comes first: {answer}");
    });
}

fn killed_in(dir: &Path, action: &str, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::changes"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(ACTION, action)
        .env(KILL_AT, point)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{action}, {point}: {status}");
}

session_cases! {
    a_kill_at_any_step_of_a_change_moves_everything_or_nothing, check_change,
    after_hold => ("after hold", false),
    after_a_session_is_held => ("after a session is held", false),
    after_the_plan_of_a_birth => ("after the plan of a birth", false),
    after_the_birth_mark => ("after the birth mark", false),
    after_the_new_session_is_prepared => ("after the new session is prepared", false),
    before_take => ("before take", false),
    after_take => ("after take", true),
    after_a_session_took_over => ("after a session took over", true),
    after_ended => ("after ended", true),
    before_end => ("before end", true),
    after_end => ("after end", true),
    after_the_change_ended => ("after the change ended", true),
}

fn check_change(point: &str, taken: bool) {
    let (directory, machine) = new_one();
    let dir = directory.path();
    process(begins(dir, &machine, true));
    gone(dir);
    killed_in(dir, "there", point);
    gone(dir);
    // What the killed process sent is not known here, and must not matter.
    for start in 0..2 {
        observed_process(async {
            let controller = runs(dir, &machine).await;
            let hub = controller.hub();
            let case = format!("{point}, start {start}");
            assert!(!hub.is_left_out(MOVED), "{case}");
            nothing_is_open(&controller, &case);
            let receipt = if taken { "accepted" } else { "failed" };
            assert_eq!(
                state_of(&controller, MOVED).as_deref(),
                Some(receipt),
                "{case}"
            );
            if taken {
                assert_eq!(
                    items(&controller),
                    [Vec::<String>::new(), Vec::new()],
                    "{case}"
                );
                let id = &created(dir)[0];
                assert_eq!(
                    state_of(&controller, id).as_deref(),
                    Some("accepted"),
                    "{case}"
                );
                let [_, drafts] = items_of(&controller, id);
                // The message can come back as a draft that only a person sends.
                let moved: Vec<_> = drafts.iter().filter(|id| *id != FIRST).collect();
                assert_eq!(moved, ["draft", "waits"], "{case}");
            } else {
                assert_eq!(items(&controller), waiting(), "{case}");
                for id in created(dir) {
                    assert_eq!(
                        items_of(&controller, &id),
                        [Vec::<String>::new(), Vec::new()]
                    );
                }
            }
            assert!(first(&machine) <= 1, "{case}");
            if taken {
                // The first prompt can still be on its way. Only that one may leave.
                drive(machine.settled()).await;
                let sent = machine.after_actor_drive().await;
                assert!(
                    sent.len() <= 1 && sent.iter().all(|p| p.id == FIRST),
                    "{case}: {sent:?}"
                );
            } else {
                drive(nothing_leaves(&machine, 0)).await;
                assert!(
                    machine.after_actor_drive().await.is_empty(),
                    "{case}: late send"
                );
                if start == 1 {
                    is_free(&controller, MOVED).await;
                }
            }
            controller.end(End::Crash).await;
        });
        gone(dir);
    }
}

/// `MOVED` goes on with the work of `OTHER`, which is in the Trash.
pub(super) async fn goes_on(controller: &HubController, dir: &Path) {
    shift_of(controller, dir, "home", OTHER).await;
    handed_over(controller).await;
    with_actors(controller, dir, &[MOVED, OTHER]).await;
    let (person, old) = (owner(), [OTHER.to_owned()]);
    let trashed = session_trash::trash(controller.state(), &person, &[], &old);
    trashed.await.unwrap();
}

/// The database refuses what `when` says.
pub(super) fn refuses_in(database: &Path, when: &str, refuses: bool) {
    let db = Connection::open(database).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let sql = match refuses {
        true => format!("CREATE TRIGGER refuses {when} BEGIN SELECT RAISE(ABORT, 'no space'); END"),
        false => "DROP TRIGGER refuses".to_owned(),
    };
    db.execute_batch(&sql).unwrap();
}

/// The main Store refuses the receipt of the new session.
fn refuses_the_receipt(dir: &Path, refuses: bool) {
    let key = crate::session_context::key(MOVED);
    let when = format!("BEFORE UPDATE ON settings WHEN NEW.key='{key}'");
    refuses_in(&dir.join("matrix.sqlite"), &when, refuses);
}

/// The messages are back, and only the receipt is not written. A short failure is
/// nobody's concern, and after a long one the next request finishes it.
#[test]
fn a_receipt_that_fails_leaves_no_session_held() {
    let written = "after the receipt was written";
    for case in ["short", "long", written] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        process(prepared(dir, &machine, false));
        process(async {
            let controller = runs(dir, &machine).await;
            goes_on(&controller, dir).await;
            if case == written {
                let state = Arc::clone(controller.state());
                let request = serde_json::from_value(json!({"operation": "op"})).unwrap();
                let person = person_of(&controller);
                let back = session_context::cancel::take_back(state, person, MOVED.into(), request);
                let answer = failing_at(written, Box::pin(back)).await;
                assert!(answer.is_ok(), "{answer:?}");
            } else {
                refuses_the_receipt(dir, true);
                let ends = async {
                    if case == "short" {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        refuses_the_receipt(dir, false);
                    }
                };
                let ((status, answer), ()) = tokio::join!(take_back(&controller), ends);
                assert_eq!(status.is_success(), case == "short", "{case}: {answer}");
            }
            let rows = [OTHER, MOVED].map(|id| items_of(&controller, id));
            let message: &[&str] = if case == "long" { &[FIRST] } else { &[] };
            assert_eq!(rows[0], [vec![], vec!["draft".to_owned()]], "{case}");
            assert_eq!(rows[1][0], message, "{case}");
            if case == "long" {
                refuses_the_receipt(dir, false);
            }
            let (status, answer) = take_back(&controller).await;
            assert!(status.is_success(), "{case}: {answer}");
            assert_eq!(answer["text"], "the first message", "{case}");
            nothing_is_open(&controller, case);
            for id in [OTHER, MOVED] {
                let state = state_of(&controller, id);
                assert_eq!(state.as_deref(), Some("cancelled"), "{id}, {case}");
            }
            assert_eq!(items_of(&controller, MOVED), <[Vec<String>; 2]>::default());
            nothing_leaves(&machine, 0).await;
            is_free(&controller, OTHER).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

session_cases! {
    a_kill_at_any_step_of_the_way_back_moves_everything_or_nothing, check_way_back,
    after_hold => ("after hold", false),
    after_a_session_is_held => ("after a session is held", false),
    before_take => ("before take", false),
    after_take => ("after take", true),
    after_a_session_took_over => ("after a session took over", true),
    after_the_receipt_was_written => ("after the receipt was written", true),
    after_the_first_receipt => ("after the first receipt", true),
    after_ended => ("after ended", true),
    before_end => ("before end", true),
    after_end => ("after end", true),
}

fn check_way_back(point: &str, taken: bool) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, false));
    process(async {
        let controller = runs(dir, &machine).await;
        goes_on(&controller, dir).await;
        controller.end(End::Release).await;
    });
    gone(dir);
    killed_in(dir, "back", point);
    gone(dir);
    for start in 0..2 {
        observed_process(async {
            let controller = runs(dir, &machine).await;
            let case = format!("{point}, start {start}");
            let rows = [OTHER, MOVED].map(|id| items_of(&controller, id));
            let there = match taken {
                true => json!([[[], ["draft"]], [[], []]]),
                false => json!([[[], []], [[FIRST], ["draft"]]]),
            };
            assert_eq!(json!(rows), there, "{case}");
            nothing_is_open(&controller, &case);
            let receipt = if taken { "cancelled" } else { "accepted" };
            for id in [OTHER, MOVED] {
                let state = state_of(&controller, id);
                assert_eq!(state.as_deref(), Some(receipt), "{id}, {case}");
            }
            if start == 1 {
                let (status, answer) = take_back(&controller).await;
                assert!(status.is_success(), "{case}: {answer}");
                assert_eq!(answer["text"], "the first message", "{case}");
                let [old, new] = seen(&controller).try_into().unwrap();
                assert_eq!(old, (false, [vec![], vec!["draft".to_owned()]]), "{case}");
                assert_eq!(new.1, <[Vec<String>; 2]>::default(), "{case}");
                is_free(&controller, OTHER).await;
            }
            drive(nothing_leaves(&machine, 0)).await;
            assert!(
                machine.after_actor_drive().await.is_empty(),
                "{case}: late send"
            );
            controller.end(End::Crash).await;
        });
        gone(dir);
    }
}
