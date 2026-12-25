use futures::future::BoxFuture;
use serde_json::json;

use super::super::lost_prompt::tests::{Restarted, late, running_with};
use super::super::observe;
use super::*;
use crate::core::{ActorView, Event};
use crate::managed_calls::lifecycle::State as CallState;
use crate::matrix_session_rules::{
    transfer::{Reason, Record as Transferred},
    work,
};
use crate::server::actor_commands::{
    ActorCommand, ActorCommands, Answer, Changes, Moved, OpenLease, Transfer,
};
use crate::server::managed_calls::moved_session::tests::{Fake, Lost};
use std::sync::Arc;

struct Actors(Arc<Fake>);

impl ActorCommands for Actors {
    fn changes(self: Arc<Self>) -> Arc<dyn Changes> {
        unreachable!("a call only gives work")
    }

    fn give(&self, _: ActorCommand) -> BoxFuture<'_, Answer> {
        unreachable!("a call only gives work")
    }

    fn transfer(&self, _: Transfer) -> BoxFuture<'_, Result<Option<Transferred>>> {
        unreachable!("a call only gives work")
    }

    fn move_draft(self: Arc<Self>, _: Moved) -> BoxFuture<'static, Result<Answer, Reason>> {
        unreachable!("a call only gives work")
    }

    fn settle_moves(&self) -> BoxFuture<'_, Result<()>> {
        unreachable!("a call only gives work")
    }

    fn work<'a>(
        &'a self,
        session: &'a str,
        command: work::Command,
    ) -> BoxFuture<'a, Result<Option<work::Answer>>> {
        Box::pin(moved::Desk::give(&*self.0, session, command))
    }

    fn look<'a>(
        &'a self,
        session: &'a str,
        items: work::Look,
    ) -> BoxFuture<'a, Result<work::Seen>> {
        Box::pin(moved::Desk::look(&*self.0, session, items))
    }

    fn open_leases(&self, _: work::WorkKind) -> Result<Vec<OpenLease>> {
        unreachable!("a call only gives work")
    }

    fn open_transfers(&self) -> Result<Vec<(String, String)>> {
        unreachable!("a call only gives work")
    }

    fn held_prompts<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Vec<crate::server::actor_commands::HeldPrompts>>> {
        unreachable!("a call only gives work")
    }

    fn release_prompts<'a>(&'a self, _: &'a str, _: Vec<i64>) -> BoxFuture<'a, Result<()>> {
        unreachable!("a call only gives work")
    }
}

/// A running call whose child belongs to an actor.
struct Case {
    call: Restarted,
    actor: Arc<Fake>,
}

impl Case {
    async fn new() -> Self {
        // No card of this Provider is retired, which would end the call.
        let call = running_with("antigravity").await;
        let actor = Arc::<Fake>::default();
        let state = &call.fixture.state;
        let commands = &state.session_maintenance.commands;
        assert!(commands.install(Arc::new(Actors(actor.clone()))));
        state.hub.show_actor("child", Some(ActorView::default()));
        Self { call, actor }
    }

    async fn having(state: RoundState) -> Self {
        let case = Self::new().await;
        case.actor.has_round("call", state);
        case
    }

    fn state(&self) -> &AppState {
        &self.call.fixture.state
    }

    async fn give(&self) {
        let store = self.state().store.as_ref().unwrap();
        let request = store.managed_call_input("parent", "call").await.unwrap();
        let (state, record) = (self.state(), &self.call.record);
        assert!(given(state, store, record, &request.unwrap()).await);
        assert!(!self.state().hub.has_queued_cmid("child", &cmid("call")));
    }

    /// Follow the call once with another cursor or a request to stop it.
    async fn step(&mut self, change: impl FnOnce(&mut Record)) -> (CallState, Option<String>) {
        change(&mut self.call.record);
        self.call.look(late()).await
    }

    async fn look(&mut self) -> (CallState, Option<String>) {
        self.step(|_| ()).await
    }

    fn push(&self, kind: &str, text: &str, cmid: Option<String>) {
        let update = json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}});
        let event = Event::Update { update };
        self.state().hub.push_tagged("child", event, cmid);
    }

    fn end_turn(&self) {
        let event = Event::TurnEnd {
            usage: None,
            stop_reason: "end_turn".into(),
        };
        self.state().hub.push("child", event);
    }
}

fn failed(code: &str) -> (CallState, Option<String>) {
    (CallState::Failed, Some(code.into()))
}

const RUNNING: (CallState, Option<String>) = (CallState::Running, None);

/// Whatever step loses its command or answer, repeats bring the prompt to the child
/// once, and the Hub never gets it.
#[tokio::test]
async fn the_actor_gets_the_prompt_once() {
    for at in 0..8 {
        for lost in [Lost::Command, Lost::Answer] {
            let case = Case::new().await;
            case.actor.does(Some((at, lost)), None, false);
            case.give().await;
            assert!(case.actor.queued().len() <= 1);
            case.actor.does(None, None, false);
            for _ in 0..2 {
                case.give().await;
                assert_eq!(case.actor.queued(), ["call"], "{at} {lost:?}");
                assert_eq!(case.actor.held(), 1, "the child holds the call");
            }
        }
    }
}

#[tokio::test]
async fn a_prompt_of_the_hub_is_not_given_to_the_actor() {
    let case = Case::new().await;
    case.push("user_message_chunk", "check", Some(cmid("call")));
    case.give().await;
    assert!(case.actor.queued().is_empty());
    assert!(!take_back(case.state(), &case.call.record).await.unwrap());
}

#[tokio::test]
async fn a_child_that_refuses_ends_the_call_or_is_asked_again() {
    for (reason, ends) in [
        (Refusal::Trashed, true),
        (Refusal::Reserved, false),
        (Refusal::Full, false),
    ] {
        let case = Case::new().await;
        case.actor.does(None, Some(reason), false);
        case.give().await;
        let store = case.state().store.as_ref().unwrap();
        let call = store.managed_call("parent", "call").await.unwrap().unwrap();
        let code = call.error.map(|error| error.code);
        assert_eq!(code.as_deref(), ends.then_some("child_removed"));
        assert!(case.actor.queued().is_empty());
    }
}

/// `look` also checks that the Hub sends nothing.
#[tokio::test]
async fn a_call_goes_by_what_the_actor_says_of_the_prompt() {
    let mut case = Case::having(RoundState::Waiting).await;
    assert_eq!(case.look().await, RUNNING);
    let mut case = Case::having(RoundState::Sending).await;
    assert_eq!(case.look().await, RUNNING);
    let mut case = Case::having(RoundState::NeverStarted).await;
    assert_eq!(case.look().await, failed("launch_lost"));
    let mut case = Case::having(RoundState::Unconfirmed { from_seq: None }).await;
    assert_eq!(case.look().await, failed("prompt_unconfirmed"));
    assert!(case.actor.queued().is_empty());
    let mut case = Case::having(RoundState::Waiting).await;
    case.actor.does(Some((0, Lost::Command)), None, false);
    assert_eq!(case.look().await, RUNNING);
}

/// The answer to an earlier call comes late, after the cursor of this one.
#[tokio::test]
async fn an_earlier_answer_is_not_taken_for_this_one() {
    let unconfirmed = RoundState::Unconfirmed { from_seq: None };
    for started in [false, true] {
        let mut case = Case::having(unconfirmed).await;
        case.push("agent_message_chunk", "earlier", None);
        case.end_turn();
        let from_seq = case.state().hub.last_event_seq("child").unwrap() + 1;
        if started {
            case.actor
                .has_round("call", RoundState::Started { from_seq });
            assert_eq!(case.look().await, RUNNING);
        }
        case.push("user_message_chunk", "check", Some(cmid("call")));
        assert_eq!(case.look().await, RUNNING);
        case.push("agent_message_chunk", "this one", None);
        case.end_turn();
        assert_eq!(case.look().await, (CallState::Completed, None));
        let store = case.state().store.as_ref().unwrap();
        let call = store.managed_call("parent", "call").await.unwrap().unwrap();
        assert_eq!(call.result.unwrap()["text"], "this one");
    }
    let mut case = Case::having(unconfirmed).await;
    case.push("agent_message_chunk", "earlier", None);
    case.end_turn();
    assert_eq!(case.look().await, failed("prompt_unconfirmed"));
}

async fn cancel(case: &mut Case) -> CallState {
    let store = case.state().store.clone().unwrap();
    let mut next = case.call.record.clone();
    next.cancel_requested_at_ms = Some(1_003);
    next.revision += 1;
    let asked = store.advance_managed_call(&case.call.record, &next).await;
    assert!(asked.unwrap());
    case.call.record = next;
    observe(
        &case.call.fixture.state,
        &store,
        &case.call.record,
        &mut late(),
    )
    .await;
    let call = store.managed_call("parent", "call").await.unwrap().unwrap();
    call.state
}

#[tokio::test]
async fn a_cancelled_call_takes_its_prompt_back() {
    let mut case = Case::having(RoundState::Waiting).await;
    assert_eq!(cancel(&mut case).await, CallState::Cancelled);
    case.give().await;
    assert!(case.actor.queued().is_empty());
    let mut case = Case::having(RoundState::Sending).await;
    assert_eq!(cancel(&mut case).await, CallState::Stopping);
    // Nobody knows whether it still waits, so the call does not end.
    let mut case = Case::having(RoundState::Waiting).await;
    case.actor.does(Some((1, Lost::Command)), None, false);
    assert_eq!(cancel(&mut case).await, CallState::Running);
}

/// Else the prompt could run for a call that is over.
#[tokio::test]
async fn a_call_ends_only_after_its_prompt_is_taken_back() {
    let case = Case::having(RoundState::Waiting).await;
    let store = case.state().store.as_ref().unwrap();
    let end = || {
        advance(
            case.state(),
            store,
            &case.call.record,
            fail("child_crashed", None),
        )
    };
    case.actor.does(Some((1, Lost::Command)), None, false);
    assert!(!end().await);
    case.actor.does(None, None, false);
    assert!(end().await);
    let left = moved::round_state(&*case.actor, "child", "call").await;
    assert_eq!(left.unwrap(), RoundState::NeverStarted);
}
