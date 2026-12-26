//! A click in a widget is a prompt of an actor's session. The Controller gives it
//! again after a restart, or when the person clicks again, until the transcript
//! shows it. That must never send it twice.
use super::*;
use crate::server::session_actor::sought;

const CLICK: &str = "widget-click";

async fn click(desk: &Desk) -> Admission {
    let text = ("Yes, go on".to_owned(), Vec::new());
    let (state, cmid) = (&desk.fixture.state, Some(CLICK.to_owned()));
    let person = RequestCaller::Person;
    super::super::submit(state, &person, ACTOR, text, cmid, Place::Back).await
}

fn epoch(desk: &Desk) -> u64 {
    desk.state().sent.unwrap().epoch
}

fn returned(epoch: u64) -> Rule {
    Rule::Returned {
        epoch,
        keeps_request: false,
        passes: false,
        reason: None,
    }
}

async fn pause(desk: &mut Desk, on: bool) {
    let pause = json!({"type": "set_paused", "paused": on});
    assert!(desk.ask(ACTOR, &pause).await);
}

async fn on_one(desk: &mut Desk, command: &str, list: &str) {
    let ids = desk.ids(ACTOR, list);
    assert_eq!(ids.len(), 1);
    let command = json!({"type": command, "id": ids[0], "cmid": "by-hand"});
    assert!(desk.ask(ACTOR, &command).await);
}

/// What may have become of the prompt of a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    Waits,
    OnItsWay,
    Removed,
    RemovedAfterItCameBack,
    Draft,
    Unconfirmed,
    Parked,
    Over,
}

const FATES: [Fate; 8] = [
    Fate::Waits,
    Fate::OnItsWay,
    Fate::Removed,
    Fate::RemovedAfterItCameBack,
    Fate::Draft,
    Fate::Unconfirmed,
    Fate::Parked,
    Fate::Over,
];

async fn bring_about(desk: &mut Desk, fate: Fate) {
    let waits = matches!(fate, Fate::Waits | Fate::Removed | Fate::Draft);
    pause(desk, waits).await;
    assert_eq!(click(desk).await, Admission::Accepted);
    match fate {
        Fate::Waits | Fate::OnItsWay => {}
        Fate::Removed => on_one(desk, "remove_queued", "queue").await,
        Fate::RemovedAfterItCameBack => {
            pause(desk, true).await;
            desk.worker(returned(epoch(desk))).await;
            on_one(desk, "remove_queued", "queue").await;
        }
        Fate::Draft => on_one(desk, "queued_to_draft", "queue").await,
        Fate::Unconfirmed => {
            let epoch = epoch(desk);
            desk.worker(Rule::Unconfirmed { epoch }).await;
        }
        Fate::Parked => {
            let epoch = epoch(desk);
            desk.worker(Rule::Unconfirmed { epoch }).await;
            let absent = sought(ACTOR, 1, &desk.state().sent.unwrap());
            desk.worker(Rule::NoTrace {
                epoch,
                own: absent.clone(),
                absent,
            })
            .await;
        }
        Fate::Over => {
            let epoch = epoch(desk);
            desk.worker(Rule::Delivered {
                epoch,
                from_seq: None,
            })
            .await;
            let turn = "turn-1".to_owned();
            desk.worker(Rule::TurnStarted { turn: turn.clone() }).await;
            desk.shows(CLICK).await;
            let turn = Some(turn);
            desk.worker(Rule::TurnEnded { turn, normal: true }).await;
        }
    }
    // Whatever waits may leave now, so that a second one would be seen.
    pause(desk, false).await;
}

/// How often the click is queued, a draft, or on its way.
fn copies(state: &State) -> usize {
    let sent = state.sent.as_ref().map(|sent| &sent.item);
    let items = state.queue.iter().chain(&state.drafts).chain(sent);
    items
        .filter(|item| item.cmid.as_deref() == Some(CLICK))
        .count()
}

#[tokio::test]
async fn a_click_that_is_given_again_never_sends_twice() {
    for provider in ["codex", "claude-code"] {
        for fate in FATES {
            let mut desk = Desk::new(provider).await;
            bring_about(&mut desk, fate).await;
            let before = desk.state();
            let gone = matches!(
                fate,
                Fate::Removed | Fate::RemovedAfterItCameBack | Fate::Over
            );
            assert_eq!(copies(&before), usize::from(!gone), "{provider} {fate:?}");
            let effects = desk.scalar("SELECT count(*) FROM effects");
            for _ in 0..3 {
                let answer = click(&desk).await;
                assert_eq!(answer, Admission::Repeated, "{provider} {fate:?}");
            }
            desk.drain().await;
            assert_eq!(desk.state(), before, "{provider} {fate:?}");
            let now = desk.scalar("SELECT count(*) FROM effects");
            assert_eq!(now, effects, "{provider} {fate:?}");
            assert!(desk.left.try_recv().is_err(), "the Hub sent it instead");
            desk.host.shutdown().await.unwrap();
        }
    }
}
