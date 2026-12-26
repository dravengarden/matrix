//! Never do two agents get a notice of a replaced session, and one always does,
//! whatever happens between two steps.
use super::{super::tests::Case, *};
use crate::server::{
    background_commands,
    client_commands::actor::tests::{ACTOR, Desk, HUB, forks::with_a_store},
    session_actor::commands::Fault,
};

const NEXT: &str = "the-next";
const NOTICE: &str = "session-notice:a-target:prompt";
const TEXT: &str = "the turn ended";

struct Replaced {
    case: Case,
    next: &'static str,
    _writer: Option<tokio::sync::watch::Sender<bool>>,
}

impl Replaced {
    /// Its notice waits at the actor. The one that took over has an actor too.
    async fn by_an_actor() -> Self {
        let mut case = Case::new().await;
        case.0.fixture.add(NEXT, "codex", false).await;
        case.0.move_in(NEXT, "codex").await;
        let pause = json!({"type": "set_paused", "paused": true});
        assert!(case.0.ask(NEXT, &pause).await);
        Self::with(case, NEXT, None).await
    }

    async fn by_the_hub() -> Self {
        let account = "00000000-0000-4000-8000-000000000001";
        let (desk, writer) = with_a_store(Some(account), "codex").await;
        let mut desk: Desk = desk;
        assert!(
            desk.ask(HUB, &json!({"type": "set_paused", "paused": true}))
                .await
        );
        Self::with(Case::on(desk).await, HUB, Some(writer)).await
    }

    async fn with(
        case: Case,
        next: &'static str,
        writer: Option<tokio::sync::watch::Sender<bool>>,
    ) -> Self {
        handoff::copy(case.state(), case.store(), (ACTOR, None), NOTICE, TEXT)
            .await
            .unwrap();
        assert_eq!(case.queued_in(ACTOR), [NOTICE]);
        Self {
            case,
            next,
            _writer: writer,
        }
    }

    async fn relay(&self) -> anyhow::Result<bool> {
        all(self.case.state(), ACTOR, self.next).await
    }

    /// The first step.
    async fn mark(&self) {
        let over = HandingOver {
            to: self.next.into(),
            text: TEXT.into(),
        };
        let store = self.case.store();
        assert!(
            store
                .hand_notice_over(ACTOR, NOTICE, &over, 1)
                .await
                .unwrap()
        );
    }

    /// The second step.
    async fn give_back(&self) -> bool {
        let because = (NoticeDeliveryState::Unknown, "handed_off");
        let desk = desk(self.case.state());
        take_back(&desk, self.case.store(), ACTOR, NOTICE, because)
            .await
            .unwrap()
    }

    fn copy_id(&self) -> String {
        handoff::relay_cmid(ACTOR, NOTICE, self.next)
    }

    /// Only the next session has it, also when everything is looked at again.
    async fn went_over(&self, why: &str) {
        for _ in 0..2 {
            assert_eq!(self.case.queued_in(ACTOR), [""; 0], "{why}");
            assert_eq!(self.case.queued_in(self.next), [self.copy_id()], "{why}");
            assert_eq!(
                self.end().await,
                (NoticeDeliveryState::Unknown, "handed_off")
            );
            assert!(self.relay().await.unwrap());
            self.case.next_process().await;
        }
    }

    async fn end(&self) -> (NoticeDeliveryState, &'static str) {
        let row = self.case.store().peer_notice(ACTOR, NOTICE).await.unwrap();
        let row = row.unwrap().ledger;
        let reason = match row.reason.as_deref() {
            None => "",
            Some("handed_off") => "handed_off",
            Some("withdrawn") => "withdrawn",
            Some(other) => panic!("{other}"),
        };
        (row.state, reason)
    }
}

#[tokio::test]
async fn a_notice_goes_to_the_session_that_took_over() {
    for replaced in [
        Box::pin(Replaced::by_an_actor()).await,
        Box::pin(Replaced::by_the_hub()).await,
    ] {
        assert!(replaced.relay().await.unwrap());
        replaced.went_over(replaced.next).await;
    }
}

#[tokio::test]
async fn a_crash_at_any_step_of_a_relay_neither_loses_nor_doubles_the_notice() {
    for at_the_hub in [false, true] {
        for step in 0..4 {
            let replaced = if at_the_hub {
                Box::pin(Replaced::by_the_hub()).await
            } else {
                Box::pin(Replaced::by_an_actor()).await
            };
            let (state, store) = (replaced.case.state(), replaced.case.store());
            match step {
                0 => replaced.mark().await,
                // The word to the session is lost, or its answer.
                1 | 2 => {
                    let fault = [Fault::DiesBefore, Fault::DiesAfter][step - 1];
                    replaced.case.0.fail(&[fault]);
                    let died = replaced.case.0.commands.died.notified();
                    tokio::select! {
                        relayed = replaced.relay() => panic!("{relayed:?}"),
                        () = died => {}
                    }
                }
                _ => {
                    replaced.mark().await;
                    assert!(replaced.give_back().await);
                    let text = handoff::relay_text(ACTOR, TEXT);
                    let to = (replaced.next, owner(state));
                    let to = (to.0, to.1.as_deref());
                    let id = replaced.copy_id();
                    let copied = handoff::copy(state, store, to, &id, &text);
                    assert!(copied.await.unwrap());
                }
            }
            replaced.case.next_process().await;
            replaced.went_over(&format!("{step} {at_the_hub}")).await;
        }
    }
}

fn owner(state: &AppState) -> Option<String> {
    state.hub.session_info(ACTOR).unwrap().meta.owner_user_id
}

/// The queue of the old session goes on between the first look and the second step.
#[tokio::test]
async fn a_notice_that_is_on_its_way_stays() {
    let mut replaced = Box::pin(Replaced::by_an_actor()).await;
    replaced.mark().await;
    let go_on = json!({"type": "set_paused", "paused": false});
    assert!(replaced.case.0.ask(ACTOR, &go_on).await);
    replaced.case.0.drain().await;
    assert!(replaced.case.0.state().flight.pending.is_some());
    replaced.case.next_process().await;
    for _ in 0..2 {
        assert_eq!(replaced.case.queued_in(NEXT), [""; 0]);
        assert_eq!(replaced.end().await, (NoticeDeliveryState::Enqueued, ""));
        replaced.relay().await.unwrap();
        replaced.case.next_process().await;
    }
}

/// "Continue here" on the old session, after it has given the notice back.
#[tokio::test]
async fn a_notice_that_was_given_back_goes_over_although_the_old_session_goes_on() {
    let mut replaced = Box::pin(Replaced::by_an_actor()).await;
    replaced.mark().await;
    assert!(replaced.give_back().await);
    replaced.case.state().hub.set_handoff_resumed(ACTOR, true);
    let go_on = json!({"type": "set_paused", "paused": false});
    assert!(replaced.case.0.ask(ACTOR, &go_on).await);
    replaced.case.0.drain().await;
    assert!(replaced.case.0.state().flight.pending.is_none());
    replaced.case.next_process().await;
    replaced.went_over("resumed").await;
}

/// The next one was deleted for good before it had the notice.
#[tokio::test]
async fn a_notice_that_nobody_else_can_get_comes_back() {
    let mut replaced = Box::pin(Replaced::by_an_actor()).await;
    replaced.next = "nobody";
    replaced.mark().await;
    assert!(replaced.give_back().await);
    for _ in 0..2 {
        replaced.case.next_process().await;
        let again = handoff::relay_cmid(ACTOR, NOTICE, ACTOR);
        assert_eq!(replaced.case.queued_in(ACTOR), [again]);
        assert_eq!(
            replaced.end().await,
            (NoticeDeliveryState::Unknown, "handed_off")
        );
    }
}

/// The agent reads the result between the first look and the second step.
#[tokio::test]
async fn a_notice_that_was_read_meanwhile_goes_nowhere() {
    let replaced = Box::pin(Replaced::by_an_actor()).await;
    replaced.mark().await;
    let because = (NoticeDeliveryState::Consumed, "withdrawn");
    let desk = desk(replaced.case.state());
    let read = take_back(&desk, replaced.case.store(), ACTOR, NOTICE, because);
    assert!(read.await.unwrap());
    for _ in 0..2 {
        replaced.case.next_process().await;
        assert!(replaced.relay().await.unwrap());
        assert_eq!(replaced.case.queued_in(NEXT), [""; 0]);
        assert_eq!(
            replaced.end().await,
            (NoticeDeliveryState::Consumed, "withdrawn")
        );
    }
}

/// The replaced session is deleted for good while its notice is on its way.
#[tokio::test]
async fn a_deletion_first_ends_what_is_on_its_way() {
    for next in [NEXT, "nobody"] {
        let mut replaced = Box::pin(Replaced::by_an_actor()).await;
        replaced.next = next;
        replaced.mark().await;
        let (state, store) = (replaced.case.state(), replaced.case.store());
        give_up(state, ACTOR).await.unwrap();
        background_commands::leased::give_up(state, ACTOR)
            .await
            .unwrap();
        assert!(store.waiting_notices(ACTOR).await.unwrap().is_empty());
        assert!(store.leaving_notices().await.unwrap().is_empty());
        replaced.case.next_process().await;
        assert_eq!(replaced.case.queued_in(ACTOR), [""; 0], "{next}");
        let over = replaced.case.queued_in(NEXT);
        assert_eq!(over.len(), usize::from(next == NEXT));
        assert!(replaced.case.0.state().flight.pending.is_none());
    }
}

/// The owner took it out of the queue, so nobody gets it.
#[tokio::test]
async fn a_notice_that_the_owner_removed_goes_nowhere() {
    let mut replaced = Box::pin(Replaced::by_an_actor()).await;
    let id = replaced.case.0.ids(ACTOR, "queue").remove(0);
    let remove = json!({"type": "remove_queued", "id": id});
    assert!(replaced.case.0.ask(ACTOR, &remove).await);
    assert!(replaced.relay().await.unwrap());
    replaced.case.next_process().await;
    assert_eq!(replaced.case.queued_in(NEXT), [""; 0]);
    assert_eq!(
        replaced.end().await,
        (NoticeDeliveryState::Unknown, "withdrawn")
    );
}
