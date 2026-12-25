//! A draft on its way from one session to another, with both kinds of sessions.
use super::*;
use crate::{
    core::DraftSchedule,
    matrix_session_rules::{
        session::{Origin, State},
        transfer::Reason,
    },
    server::actor_commands::{ActorCommands as _, Moved},
};

const HUB_TOO: &str = "also-of-the-hub";
const OTHER: &str = "of-another-actor";
const LATER: i64 = 4_000_000_000_000;

fn peer() -> RequestCaller {
    RequestCaller::agent("peer")
}

async fn four(provider: &str) -> Desk {
    let desk = Desk::new(provider).await;
    let account = "00000000-0000-4000-8000-000000000001";
    for id in [HUB_TOO, OTHER] {
        add(&desk.fixture, id, provider, account).await;
    }
    tell_to(
        &desk.host,
        OTHER,
        "begin",
        &begin(desk.hub(), OTHER, provider),
    )
    .await;
    desk
}

fn state(desk: &Desk, session: &str) -> State {
    state_of(&desk.host, session)
}

fn to(session: &str, id: &str) -> Value {
    json!({"type": "move_draft", "id": id, "to_session": session})
}

fn draft(cmid: &str) -> Value {
    json!({"type": "add_draft", "text": format!("text of {cmid}"), "cmid": cmid,
        "content": [{"type": "text", "text": "more"}]})
}

fn later(cmid: &str) -> Value {
    json!({"type": "schedule_draft", "text": "later", "content": [], "cmid": cmid,
        "fire_at_ms": LATER, "delivery": "front"})
}

fn timers(desk: &Desk, session: &str) -> Vec<DraftSchedule> {
    let (_, drafts) = desk.hub().queue_and_drafts(session, |_| true).unwrap();
    drafts.into_iter().filter_map(|row| row.schedule).collect()
}

/// Clients see the same in the Hub's sessions and in those of the actors.
#[tokio::test]
async fn a_moved_draft_looks_the_same_for_both_kinds_of_sessions() {
    for provider in ["codex", "claude-code"] {
        let mut desk = four(provider).await;
        for (round, caller) in [RequestCaller::Person, peer()].into_iter().enumerate() {
            let new = |cmid: &str| draft(&format!("{cmid}{round}"));
            let timed = later(&format!("t{round}"));
            for (source, target) in [(HUB, HUB_TOO), (ACTOR, OTHER)] {
                for command in [&new("a"), &new("recovery-"), &timed, &new("b")] {
                    assert!(desk.ask(source, command).await, "{command}");
                }
                assert!(desk.ask(target, &new("own")).await);
                let ids = desk.ids(source, "drafts");
                for id in &ids[1..] {
                    assert!(desk.ask_as(source, &caller, &to(target, id)).await);
                }
                // Repeated, it moves nothing.
                desk.ask_as(source, &caller, &to(target, &ids[1])).await;
                assert_eq!(desk.ids(source, "drafts"), ids[..1]);
                assert_eq!(desk.ids(target, "drafts")[1..], ids[1..]);
                assert_eq!(timers(&desk, source).len(), 0);
                assert_eq!(timers(&desk, target)[0].fire_at_ms, LATER);
            }
            assert_eq!(desk.seen(HUB), desk.seen(ACTOR));
            assert_eq!(desk.seen(HUB_TOO), desk.seen(OTHER));
            for session in [ACTOR, OTHER] {
                assert_eq!(state(&desk, session).held_drafts, []);
            }
            for session in [HUB, HUB_TOO, ACTOR, OTHER] {
                let clear = json!({"type": "clear_drafts"});
                assert!(desk.ask(session, &clear).await);
                assert_eq!(desk.ids(session, "drafts"), Vec::<String>::new());
            }
        }
        desk.host.shutdown().await.unwrap();
    }
}

fn moved(id: &str) -> Moved {
    Moved {
        from: ACTOR.into(),
        draft: id.into(),
        to: OTHER.into(),
        by: Origin::Owner,
    }
}

/// How often clients see the draft with this ID.
fn places(desk: &Desk, id: &str) -> [bool; 2] {
    [ACTOR, OTHER].map(|session| desk.ids(session, "drafts").contains(&id.to_owned()))
}

/// The process ends before or after any commit of the move. Until the next
/// start nobody sees the draft twice, and then it is free in one session.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_that_breaks_off_leaves_the_draft_in_one_session() {
    let mut desk = four("codex").await;
    // The offer, the draft with its answer, the question, the end of the offer
    // and the end of the transfer.
    for step in 0..5 {
        for dies in [Fault::DiesBefore, Fault::DiesAfter] {
            let case = format!("{step} {dies:?}");
            let cmid = format!("d{step}{dies:?}");
            assert!(desk.ask(ACTOR, &draft(&cmid)).await);
            let id = desk.ids(ACTOR, "drafts").pop().unwrap();
            let mut faults = vec![Fault::Nothing; step];
            faults.push(dies);
            desk.fail(&faults);
            let moving = tokio::spawn(desk.commands.clone().move_draft(moved(&id)));
            desk.commands.died.notified().await;
            moving.abort();
            let seen = places(&desk, &id);
            assert_ne!(seen, [true, true], "{case}");
            let held = |session| state(&desk, session).is_held(&id);
            let commits = step + usize::from(dies == Fault::DiesAfter);
            let on_its_way = (1..5).contains(&commits);
            assert_eq!(held(ACTOR) || held(OTHER), on_its_way, "{case}");

            for _ in 0..2 {
                desk.commands.settle_moves().await.unwrap();
            }
            let taken = commits >= 2;
            assert_eq!(places(&desk, &id), [!taken, taken], "{case}");
            for session in [ACTOR, OTHER] {
                assert_eq!(state(&desk, session).held_drafts, [], "{case}");
            }
            let home = if taken { OTHER } else { ACTOR };
            // Its text came along, and it can be used.
            let row = &desk.value(home)["drafts"];
            let row = row.as_array().unwrap().iter().find(|row| row["id"] == id);
            assert_eq!(row.unwrap()["text"], format!("text of {cmid}"), "{case}");
            assert!(
                desk.ask(home, &json!({"type": "remove_draft", "id": id}))
                    .await
            );
            assert_eq!(places(&desk, &id), [false, false], "{case}");
        }
    }
    desk.host.shutdown().await.unwrap();
}

/// Each command of the move fails once, before or after its commit.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_goes_on_after_an_error_of_the_ledger() {
    let mut desk = four("codex").await;
    for step in 0..6 {
        for fault in [Fault::Before, Fault::After] {
            let case = format!("{step} {fault:?}");
            assert!(desk.ask(ACTOR, &draft(&format!("d{step}{fault:?}"))).await);
            let id = desk.ids(ACTOR, "drafts").pop().unwrap();
            let mut faults = vec![Fault::Nothing; step];
            faults.push(fault);
            desk.fail(&faults);
            let answer = desk.commands.clone().move_draft(moved(&id)).await;
            desk.commands.faults.lock().clear();
            // If the draft was not handed over, the other session is asked not
            // to take it any more, so that nothing comes late.
            let taken = answer != Err(Reason::NeverTold);
            assert_eq!(
                taken,
                (step, fault) != (1, Fault::Before),
                "{case}: {answer:?}"
            );
            assert_eq!(places(&desk, &id), [!taken, taken], "{case}");
            for session in [ACTOR, OTHER] {
                assert_eq!(state(&desk, session).held_drafts, [], "{case}");
            }
        }
    }
    desk.host.shutdown().await.unwrap();
}

/// Two clients move the same draft, and one of them to and fro.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_moves_leave_one_draft() {
    let mut desk = four("codex").await;
    assert!(desk.ask(ACTOR, &draft("d")).await);
    let id = desk.ids(ACTOR, "drafts").pop().unwrap();
    for round in 0..10 {
        let back = Moved {
            from: OTHER.into(),
            to: ACTOR.into(),
            ..moved(&id)
        };
        let ways = [moved(&id), moved(&id), back];
        let moves = ways.map(|way| tokio::spawn(desk.commands.clone().move_draft(way)));
        for moving in moves {
            moving.await.unwrap().ok();
        }
        let places = places(&desk, &id);
        assert_ne!(places[0], places[1], "round {round}");
        for session in [ACTOR, OTHER] {
            assert_eq!(state(&desk, session).held_drafts, []);
        }
    }
    desk.host.shutdown().await.unwrap();
}

/// A session that cannot take the draft leaves it where it was, and the client
/// hears why.
#[tokio::test]
async fn a_draft_that_nobody_takes_stays() {
    let mut desk = four("codex").await;
    assert!(desk.ask(ACTOR, &draft("d")).await);
    let id = desk.ids(ACTOR, "drafts").pop().unwrap();
    // The Hub says that it is being deleted, and no older word of the actor counts.
    desk.hub().set_closing(OTHER, true);
    let answer = desk.commands.clone().move_draft(moved(&id)).await;
    assert_eq!(answer, Err(Reason::Trashed));
    assert_eq!(places(&desk, &id), [true, false]);
    let nowhere = Moved {
        to: "nobody".into(),
        ..moved(&id)
    };
    let answer = desk.commands.clone().move_draft(nowhere).await;
    assert_eq!(answer, Err(Reason::NeverTold));
    assert_eq!(places(&desk, &id), [true, false]);
    assert_eq!(state(&desk, ACTOR).held_drafts, []);
    // The ledger is gone: nothing moves, and the client hears it.
    desk.fail(&[Fault::Before, Fault::Before]);
    assert!(!desk.ask(ACTOR, &to(OTHER, &id)).await);
    assert_eq!(places(&desk, &id), [true, false]);
    desk.host.shutdown().await.unwrap();
}
