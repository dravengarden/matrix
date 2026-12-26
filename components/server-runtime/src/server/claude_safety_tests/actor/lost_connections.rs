//! What a lost connection leaves, for a session of the Hub and for one with an actor: the
//! same work, the same accident, and the same number of prompts sent.
use super::{
    evidence::{listen, shown},
    notices::{returned, tell},
    *,
};
use crate::server::managed_calls::{complete_and_notify, wake_notices_for_machine};

const NOTICE: &str = "call-notice:n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    Prompt,
    Notice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accident {
    /// It waits in the connection for its worker.
    Unwritten,
    /// The Machine has it and did not answer.
    Written,
    /// The Machine refused it, and the agent has ended since.
    Refused,
}

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    /// It waits in the queue again.
    queued: bool,
    /// Only a person may send it: a draft of the Hub, or uncertain for the actor.
    held: bool,
    /// How often it was sent before the Machine was back, and in all.
    sent: (usize, usize),
    queued_after: bool,
}

struct Side {
    actors: Actors,
    machine: Machine,
    of_actor: bool,
    id: &'static str,
}

impl Side {
    fn queued(&self) -> bool {
        let id = Some(self.id.to_owned());
        if self.of_actor {
            let queue = state(&self.actors.host, "s").queue;
            return queue.iter().any(|item| item.cmid == id);
        }
        let rows = self.actors.hub.hub().queue_and_drafts("s", |_| true);
        rows.unwrap().0.iter().any(|row| row.cmid == id)
    }

    fn held(&self) -> bool {
        if self.of_actor {
            let sent = state(&self.actors.host, "s").sent;
            return sent.is_some_and(|sent| sent.stage == Stage::Unconfirmed);
        }
        let rows = self.actors.hub.hub().queue_and_drafts("s", |_| true);
        !rows.unwrap().1.is_empty()
    }

    async fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..1_500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let of = if self.of_actor { "actor" } else { "Hub" };
        panic!("{of}, never: {what}\n{}", self.actors.hub.explain().await);
    }

    async fn give_work(&self, work: Work) {
        let hub = &self.actors.hub;
        match (self.of_actor, work) {
            (true, Work::Prompt) => {
                give(&self.actors.host, "s", "work", &submit(self.id)).await;
            }
            (true, Work::Notice) => {
                give(&self.actors.host, "s", "work", &tell(NOTICE)).await;
                give(&self.actors.host, "s", "drain", &drain()).await;
            }
            (false, Work::Prompt) => hub.submit("s", self.id, self.id).await,
            (false, Work::Notice) => complete_and_notify(&hub.hub(), &hub.store(), "s", "n").await,
        }
    }
}

async fn outcome(of_actor: bool, work: Work, accident: Accident) -> Outcome {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let (mut actors, told) = shown(directory.path(), &machine).await;
    if of_actor {
        actors.add_session("s").await;
        (actors.hub.hub()).mark_session("s", crate::core::SessionMark::Moved);
    } else {
        actors.hub.add_session_of(PROVIDER, "s").await;
    }
    maintain(&actors);
    listen(&mut actors, told);
    let id = if work == Work::Notice { NOTICE } else { "a" };
    let mut side = Side {
        actors,
        machine: machine.clone(),
        of_actor,
        id,
    };
    machine.lose_launches(accident == Accident::Unwritten);
    machine.set_silent(accident == Accident::Written);
    machine.refuse_prompts((accident == Accident::Refused).then_some("the worker takes no prompt"));
    side.give_work(work).await;
    match accident {
        Accident::Unwritten => {
            let asked = || !side.machine.asked_to_start().is_empty();
            side.until("a worker is asked for", asked).await;
        }
        Accident::Written => assert!(machine.wait_for(1).await),
        Accident::Refused => {
            side.until("it is refused", || side.machine.refusals() > 0)
                .await;
            side.until("it is back", || side.queued()).await;
            machine.end_agent("s");
            let hub = side.actors.hub.hub();
            let exited = || hub.status("s") == Some(crate::core::Status::Exited);
            side.until("the agent has ended", exited).await;
        }
    }
    side.actors.hub.disconnect();
    // The end of a notice that was written shows only later, on both sides.
    if (work, accident) != (Work::Notice, Accident::Written) {
        side.until("it has an end", || side.queued() || side.held())
            .await;
    }
    let (queued, held) = (side.queued(), side.held());
    let before = machine.settled().await.len();
    machine.lose_launches(false);
    machine.set_silent(false);
    machine.refuse_prompts(None);
    side.actors.hub.reconnect(&machine).await;
    let (hub, store) = (side.actors.hub.hub(), side.actors.hub.store());
    // As the real connection does it.
    wake_notices_for_machine(&hub, Some(&store), MACHINE).await;
    // Some rounds of maintenance.
    tokio::time::sleep(Duration::from_secs(8)).await;
    let sent = (before, machine.settled().await.len());
    let queued_after = side.queued();
    side.actors.end(End::Release).await;
    Outcome {
        queued,
        held,
        sent,
        queued_after,
    }
}

async fn alike(work: Work, accident: Accident, expected: Outcome) {
    let hub = outcome(false, work, accident).await;
    assert_eq!(hub, expected, "the Hub: {work:?} {accident:?}");
    let actor = outcome(true, work, accident).await;
    assert_eq!(actor, expected, "the actor: {work:?} {accident:?}");
}

const ONCE_AFTER: Outcome = Outcome {
    queued: true,
    held: false,
    sent: (0, 1),
    queued_after: false,
};

#[tokio::test]
async fn a_prompt_that_never_left_goes_once_when_the_machine_is_back() {
    alike(Work::Prompt, Accident::Unwritten, ONCE_AFTER).await;
}

#[tokio::test]
async fn a_notice_that_never_left_goes_once_when_the_machine_is_back() {
    alike(Work::Notice, Accident::Unwritten, ONCE_AFTER).await;
}

#[tokio::test]
async fn a_refused_notice_goes_once_when_the_machine_is_back() {
    alike(Work::Notice, Accident::Refused, ONCE_AFTER).await;
}

/// The process ends after the refusal. The next one finds the worker, and the notice
/// leaves by itself, once.
#[tokio::test]
async fn a_refused_notice_goes_once_when_the_next_process_finds_its_worker() {
    for of_actor in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let (mut actors, told) = shown(directory.path(), &machine).await;
        if of_actor {
            actors.add_session("s").await;
            (actors.hub.hub()).mark_session("s", crate::core::SessionMark::Moved);
        } else {
            actors.hub.add_session_of(PROVIDER, "s").await;
        }
        maintain(&actors);
        listen(&mut actors, told);
        machine.refuse_prompts(Some("the worker takes no prompt"));
        let mut side = Side {
            actors,
            machine: machine.clone(),
            of_actor,
            id: NOTICE,
        };
        side.give_work(Work::Notice).await;
        side.until("it is refused", || machine.refusals() > 0).await;
        side.until("it is back", || side.queued()).await;
        // The Hub tries again at once, the actor when something changes.
        let tried = machine.refusals();
        assert!(!of_actor || tried == 1, "refused {tried} times");
        side.actors.end(End::Crash).await;
        assert!(machine.settled().await.is_empty());
        machine.refuse_prompts(None);
        side.actors = if of_actor {
            let (mut actors, told) = shown(directory.path(), &machine).await;
            maintain(&actors);
            listen(&mut actors, told);
            actors
        } else {
            Actors::start(directory.path(), &machine).await
        };
        let (hub, store) = (side.actors.hub.hub(), side.actors.hub.store());
        // As the real connection does it.
        wake_notices_for_machine(&hub, Some(&store), MACHINE).await;
        let left = || !machine.delivered().is_empty();
        side.until("it leaves", left).await;
        assert_eq!(machine.settled().await.len(), 1, "of an actor: {of_actor}");
        assert!(!side.queued(), "of an actor: {of_actor}");
        side.actors.end(End::Release).await;
    }
}

/// The agent may have it, so nothing sends it again.
#[tokio::test]
async fn what_was_written_never_goes_again_when_the_machine_is_back() {
    for work in [Work::Prompt, Work::Notice] {
        let expected = Outcome {
            queued: false,
            held: work == Work::Prompt,
            sent: (1, 1),
            queued_after: false,
        };
        alike(work, Accident::Written, expected).await;
    }
}

/// The handler of a Claude session, whose actor sends nothing through the lane yet.
#[tokio::test]
async fn a_lost_connection_says_of_a_claude_prompt_only_what_is_certain() {
    for written in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut hub = HubController::start(directory.path(), &machine).await;
        let host = home(directory.path()).await;
        hub.add_session("s").await;
        begin(&host, "s").await;
        let request = decided(&host, "s", "a").await;
        machine.lose_launches(!written);
        machine.set_silent(written);
        let prompts = handler(&hub, &host);
        let lost = async {
            if written {
                assert!(machine.wait_for(1).await);
            } else {
                while machine.asked_to_start().is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
            hub.disconnect();
        };
        let (reply, ()) = tokio::join!(try_ask(&prompts, copy(&request)), lost);
        // What the lane tells the actor then.
        if written {
            assert!(reply.is_err(), "{reply:?}");
            let epoch = state(&host, "s").sent.unwrap().epoch;
            let end = decide(Rule::Unconfirmed { epoch }, None);
            give(&host, "s", "end", &end).await;
        } else {
            let reply = reply.unwrap();
            assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
            assert_eq!(reply.result[PASSES], json!(true));
            give(&host, "s", "end", &returned(&host)).await;
        }
        machine.lose_launches(false);
        machine.set_silent(false);
        drop(prompts);
        hub.reconnect(&machine).await;
        // The Hub sends nothing of it, and this attempt is not made twice.
        let prompts = handler(&hub, &host);
        assert!(try_ask(&prompts, request).await.is_err());
        assert_eq!(machine.settled().await.len(), usize::from(written));
    }
}
