//! What a change of the agent leaves when the ledger fails for longer than anybody
//! waits, when a message has the name of the first one, and when the new session is
//! not ready. No message is lost, and the next request goes on without a restart.
use super::beginnings::{can_create, created};
use super::cancelling::{seen, take_back, take_back_of};
use super::changes::{
    FIRST, begins, chosen, first, goes_on, is_free, new_one, nothing_is_open, refuses_in, sends,
    sends_with, state_of,
};
use super::prompts::state_file;
use super::*;
use crate::server::session_context;
use crate::session_context::read;

/// The ledger refuses this step of every change.
fn refuses(dir: &Path, step: &str, refuses: bool) {
    let when = format!("BEFORE INSERT ON seen_ops WHEN NEW.op_id LIKE '%transfer/change/%/{step}'");
    refuses_in(&state_file(dir), &when, refuses);
}

/// The tries end after 2.5 seconds here, and later on a busy host.
const NO_MORE_TRIES: Duration = Duration::from_secs(8);

/// The ledger works again, and nobody tries any more.
async fn stays_open(controller: &HubController, dir: &Path, step: &str, case: &str) {
    tokio::time::sleep(NO_MORE_TRIES).await;
    refuses(dir, step, false);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let actors = controller.state().session_maintenance.commands.actors();
    let changes = Arc::clone(actors.unwrap()).changes();
    let held = usize::from(step == "ended");
    assert_eq!(changes.held().unwrap().len(), held, "{case}");
    assert_eq!(changes.open().unwrap().len(), 1, "{case}");
}

fn nothing() -> [Vec<String>; 2] {
    Default::default()
}

#[test]
fn a_change_that_the_ledger_could_not_end_is_finished_by_the_next_request() {
    let cases = [
        ("ended", "again"),
        ("ended", "back"),
        ("end", "again"),
        ("end", "back"),
    ];
    in_pairs(cases, |(step, next)| {
        let case = format!("{step}, {next}");
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, true));
        gone(dir);
        // The first message waits for a worker.
        machine.lose_launches(true);
        process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            refuses(dir, step, true);
            let receipt = sends(&controller, "op", json!({})).await;
            assert_eq!(receipt["state"], "accepted", "{case}: {receipt}");
            let id = receipt["session_id"].as_str().unwrap();
            stays_open(&controller, dir, step, &case).await;
            if next == "again" {
                let again = sends(&controller, "op", json!({"revision": 1})).await;
                assert_eq!(again["session_id"], json!(id), "{case}: {again}");
            } else {
                let (status, answer) = take_back_of(&controller, id).await;
                assert!(status.is_success(), "{case}: {answer}");
                assert_eq!(answer["text"], "go on", "{case}");
            }
            nothing_is_open(&controller, &case);
            let rows = [MOVED, id].map(|id| items_of(&controller, id));
            let drafts = ["draft", "waits"].map(str::to_owned).to_vec();
            if next == "again" {
                let there = [vec![FIRST.to_owned()], drafts];
                assert_eq!(rows, [nothing(), there], "{case}");
            } else {
                assert_eq!(rows, [[Vec::new(), drafts], nothing()], "{case}");
                assert!(!controller.hub().session_is_trashed(MOVED), "{case}");
                for id in [MOVED, id] {
                    let state = state_of(&controller, id);
                    assert_eq!(state.as_deref(), Some("cancelled"), "{case}");
                }
            }
            nothing_leaves(&machine, 0).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    });
}

#[test]
fn a_way_back_that_the_ledger_could_not_end_is_finished_by_the_next_request() {
    let cases = [
        ("ended", "again"),
        ("ended", "send"),
        ("end", "again"),
        ("end", "send"),
    ];
    in_pairs(cases, |(step, next)| {
        let case = format!("{step}, {next}");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        process(prepared(dir, &machine, false));
        process(async {
            let controller = runs(dir, &machine).await;
            goes_on(&controller, dir).await;
            refuses(dir, step, true);
            let (status, answer) = take_back(&controller).await;
            assert!(status.is_success(), "{case}: {answer}");
            stays_open(&controller, dir, step, &case).await;
            if next == "again" {
                let (status, answer) = take_back(&controller).await;
                assert!(status.is_success(), "{case}: {answer}");
                assert_eq!(answer["text"], "the first message", "{case}");
            } else {
                // Whatever becomes of this request, it finishes the change first.
                let request = json!({"revision": 0, "operation": "next", "text": "next"});
                let request = serde_json::from_value(request).unwrap();
                let state = Arc::clone(controller.state());
                let person = super::beginnings::person(&controller);
                let sent = session_context::deliver(state, person, OTHER.into(), request);
                assert!(Box::pin(sent).await.is_err(), "{case}");
            }
            nothing_is_open(&controller, &case);
            let [old, new] = seen(&controller).try_into().unwrap();
            assert_eq!(old, (false, [vec![], vec!["draft".to_owned()]]), "{case}");
            assert_eq!(new.1, nothing(), "{case}");
            nothing_leaves(&machine, 0).await;
            is_free(&controller, OTHER).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    });
}

/// Whoever writes to a held session is refused, and by that it comes free. Only a new
/// attempt of theirs brings the message there.
#[test]
fn a_message_to_a_session_that_nobody_frees_any_more_frees_it() {
    let give = async |controller: &HubController, session: &str| {
        let (person, cmid) = (RequestCaller::Person, Some("later".to_owned()));
        let text = ("later".to_owned(), Vec::new());
        submit(
            controller.state(),
            &person,
            session,
            text,
            cmid,
            Place::Back,
        )
        .await
    };
    for back in [false, true] {
        let (directory, machine) = if back {
            (tempfile::tempdir().unwrap(), Machine::default())
        } else {
            new_one()
        };
        let dir = directory.path();
        if back {
            process(seeded(dir, &machine));
            process(prepared(dir, &machine, false));
        } else {
            process(begins(dir, &machine, true));
            gone(dir);
        }
        machine.lose_launches(true);
        process(async {
            let controller = runs(dir, &machine).await;
            if back {
                goes_on(&controller, dir).await;
            } else {
                can_create(&controller, true).await;
            }
            refuses(dir, "ended", true);
            if back {
                let (status, answer) = take_back(&controller).await;
                assert!(status.is_success(), "{answer}");
            } else {
                // Nothing moves, and the source cannot be freed.
                let receipt = sends_with(&controller, "before take").await;
                assert_eq!(receipt["state"], "failed", "{receipt}");
            }
            let case = format!("back: {back}");
            stays_open(&controller, dir, "ended", &case).await;
            // It fails again, and ten messages look once.
            refuses(dir, "ended", true);
            for _ in 0..10 {
                let said = give(&controller, MOVED).await;
                assert!(matches!(said, Admission::Refused(_)), "{case}: {said:?}");
            }
            let state = controller.state();
            assert!(!session_context::changing::look_again(state, MOVED));
            tokio::time::sleep(NO_MORE_TRIES).await;
            refuses(dir, "ended", false);
            tokio::time::sleep(Duration::from_secs(1)).await;
            let actors = state.session_maintenance.commands.actors().unwrap();
            let changes = Arc::clone(actors).changes();
            assert_eq!(
                changes.held().unwrap().len(),
                1,
                "{case}: it tries by itself"
            );

            let said = give(&controller, MOVED).await;
            assert!(matches!(said, Admission::Refused(_)), "{case}: {said:?}");
            until("it is free", async || {
                changes.held().unwrap().is_empty() && changes.open().unwrap().is_empty()
            })
            .await;
            nothing_leaves(&machine, 0).await;
            for id in created(dir)
                .iter()
                .map(String::as_str)
                .chain([MOVED, OTHER])
            {
                let rows = items_of(&controller, id).concat();
                assert!(
                    !rows.contains(&"later".to_owned()),
                    "{case}, {id}: {rows:?}"
                );
            }
            if !back {
                assert_eq!(
                    give(&controller, MOVED).await,
                    Admission::Accepted,
                    "{case}"
                );
                assert_eq!(
                    give(&controller, MOVED).await,
                    Admission::Repeated,
                    "{case}"
                );
            }
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

fn texts(controller: &HubController, session: &str) -> [Vec<String>; 2] {
    let rows = controller.hub().queue_and_drafts(session, |_| true);
    let (queue, drafts) = rows.unwrap();
    [queue, drafts].map(|rows| rows.into_iter().map(|row| row.text).collect())
}

/// A client names its messages, so a draft can have the name that the first message
/// for the new agent gets. Both have to stay. The Hub keeps the draft and loses the
/// message; that is a known difference, so only the actor's message is counted here.
#[test]
fn a_draft_with_the_name_of_the_first_message_is_not_lost() {
    let mut ends = Vec::new();
    for there in [false, true] {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(async {
            let controller = runs(dir, &machine).await;
            let hub = controller.hub();
            assert!(hub.ensure_resident(MOVED, "test").await.unwrap());
            let (text, caller) = ("my own words".to_owned(), RequestCaller::Person);
            hub.add_draft(MOVED, text, Vec::new(), Some(FIRST.into()), &caller);
            assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
            controller.end(End::Release).await;
        });
        gone(dir);
        process(begins(dir, &machine, there));
        gone(dir);
        let id = process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            assert_eq!(items(&controller)[1], ["draft", FIRST], "{there}");
            let receipt = sends(&controller, "op", json!({})).await;
            assert_eq!(receipt["state"], "accepted", "{there}: {receipt}");
            let id = receipt["session_id"].as_str().unwrap().to_owned();
            assert_eq!(controller.hub().is_actor_session(&id), there);
            if there {
                until("the message arrives", async || first(&machine) == 1).await;
                nothing_leaves(&machine, 1).await;
            }
            controller.end(End::Crash).await;
            id
        });
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            assert_eq!(texts(&controller, MOVED), nothing(), "{there}");
            let [queue, mut drafts] = texts(&controller, &id);
            // The Hub may not have tried to send the message before the crash.
            assert!(!there || queue.is_empty(), "{queue:?}");
            // The message can be a draft again after a crash.
            drafts.retain(|text| text != "go on");
            assert!(
                drafts.contains(&"my own words".to_owned()),
                "{there}: {drafts:?}"
            );
            ends.push(drafts);
            if there {
                nothing_leaves(&machine, 1).await;
            }
            controller.end(End::Release).await;
        });
        gone(dir);
    }
    assert_eq!(ends[0], ends[1]);
}

/// The new session exists, and its actor does not have it in time. Nothing goes
/// there, also when it is ready later or after a crash.
#[test]
fn a_new_session_that_is_not_ready_gets_nothing_and_the_next_one_works() {
    for crash in [false, true] {
        let (directory, machine) = new_one();
        let dir = directory.path();
        process(begins(dir, &machine, true));
        gone(dir);
        let open = process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            let births = &controller.state().session_maintenance.births;
            let silent = births.silence().await;
            let receipt = sends(&controller, "op", json!({})).await;
            assert_eq!(receipt["state"], "failed", "{receipt}");
            let id = receipt["session_id"].as_str().unwrap().to_owned();
            assert_eq!(created(dir), std::slice::from_ref(&id));
            assert!(controller.hub().is_left_out(&id));
            assert_eq!(items(&controller), waiting());
            nothing_is_open(&controller, "not ready");
            if crash {
                controller.end(End::Crash).await;
                drop(silent);
                return id;
            }
            drop(silent);
            until("it is ready", async || !controller.hub().is_left_out(&id)).await;
            nothing_leaves(&machine, 0).await;
            controller.end(End::Release).await;
            id
        });
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, true).await;
            let hub = controller.hub();
            assert!(!hub.is_left_out(&open), "{crash}");
            assert_eq!(items_of(&controller, &open), nothing(), "{crash}");
            assert_eq!(items(&controller), waiting(), "{crash}");
            chosen(&controller, 9).await;
            let receipt = sends(&controller, "next", json!({"revision": 9})).await;
            assert_eq!(receipt["state"], "accepted", "{crash}: {receipt}");
            let id = receipt["session_id"].as_str().unwrap();
            assert_ne!(id, open);
            assert_eq!(items(&controller), nothing(), "{crash}");
            assert_eq!(items_of(&controller, &open), nothing(), "{crash}");
            until("the message arrives", async || {
                machine.delivered().len() == 1
            })
            .await;
            nothing_leaves(&machine, 1).await;
            assert_eq!(items_of(&controller, id)[1], ["draft", "waits"], "{crash}");
            assert_eq!(
                read(&hub, MOVED).unwrap().delivery.unwrap().state,
                "accepted"
            );
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}
