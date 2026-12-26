//! Drafts that move between a session and another owner.
#![allow(clippy::unwrap_used)]

use matrix_session_rules::session::{
    Ask, Command, Context, Delivery, Effect, Event, Facts, Identity, Input, Kind, New, Origin,
    Refusal, Schedule, Session, State, Text,
};
use matrix_session_rules::transfer::{self, Answer, Reason};
use matrix_session_rules::{Now, Outcome, Rules, Status};
use proptest::prelude::*;

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

const NOW: i64 = 1_000;

fn decide(state: &State, command: Command) -> Decided {
    let facts = Facts {
        prompts_held: false,
        open: true,
        context: Context::Open,
        unread: false,
        known: Vec::new(),
    };
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(NOW))
}

fn new(id: &str) -> New {
    New {
        id: id.to_owned(),
        cmid: Some(format!("c-{id}")),
        kind: Kind::Prompt,
        text: Text::Given,
    }
}

fn add(id: &str) -> Command {
    let by = Origin::Owner;
    Command::AddDraft { new: new(id), by }
}

fn at(at_ms: i64) -> Schedule {
    Schedule {
        at_ms,
        delivery: Delivery::Queue,
        by: Some(Origin::Owner),
    }
}

fn take(id: &str, schedule: Option<Schedule>) -> Ask {
    let origin = Some(Origin::Owner);
    Ask::Take {
        new: new(id),
        origin,
        schedule,
    }
}

fn give(id: &str, same_text: bool) -> Ask {
    Ask::Give {
        draft: format!("c-{id}"),
        id: id.to_owned(),
        schedule: None,
        same_text,
    }
}

fn after(commands: impl IntoIterator<Item = Command>) -> State {
    let mut state = State::new(Identity::default(), Status::Running);
    for command in commands {
        state = decide(&state, command).unwrap().state;
    }
    state
}

/// A session with the answers that the ledger keeps for it.
#[derive(Clone, Debug)]
struct Kept {
    state: State,
    known: transfer::State,
}

impl Kept {
    fn new(state: State) -> Self {
        Self { state, known: None }
    }

    fn ask(&mut self, ask: Ask) -> Result<Option<Answer>, Refusal> {
        let command = Command::Transfer {
            transfer: "t".into(),
            ask,
            known: self.known.clone(),
        };
        let out = decide(&self.state, command)?;
        self.state = out.state;
        for effect in out.effects {
            if let Effect::Remember { record, .. } = effect {
                assert!(!self.known.as_ref().is_some_and(|known| known.ended));
                self.known = Some(record);
            }
        }
        Ok(out.events.into_iter().find_map(|event| match event {
            Event::TransferAnswered { record, .. } => Some(record.answer),
            _ => None,
        }))
    }
}

fn refused(reason: Reason) -> Option<Answer> {
    Some(Answer::Refused { reason })
}

fn ids(state: &State) -> Vec<&str> {
    state.drafts.iter().map(|item| item.id.as_str()).collect()
}

fn touches(id: &str) -> [Command; 7] {
    let (id, by) = (id.to_owned(), Origin::Owner);
    [
        Command::EditDraft {
            id: id.clone(),
            text: Text::Given,
            by: by.clone(),
        },
        Command::RemoveDraft { id: id.clone() },
        Command::SendDraft {
            id: id.clone(),
            cmid: Some("other".into()),
            front: false,
            by: by.clone(),
        },
        Command::ScheduleDraft {
            id: Some(id.clone()),
            new: new("unused"),
            at_ms: NOW,
            delivery: Delivery::Queue,
            by,
        },
        Command::UnscheduleDraft { id: id.clone() },
        Command::Steer {
            id: Some(id.clone()),
            operation: "steer".into(),
        },
        Command::OfferDraft {
            id,
            transfer: "second".into(),
            to: "elsewhere".into(),
        },
    ]
}

#[test]
fn a_restored_draft_waits_for_the_end_of_its_transfer() {
    let mut session = Kept::new(after([add("own")]));
    assert_eq!(session.ask(take("d", None)), Ok(Some(Answer::Moved)));
    for touch in touches("d") {
        let said = decide(&session.state, touch.clone()).err();
        assert_eq!(said, Some(Refusal::Held), "{touch:?}");
    }
    let mut second = Kept::new(session.state.clone());
    assert_eq!(second.ask(give("d", true)), Ok(refused(Reason::Held)));
    // The others go, and this one only changes its place.
    let order = vec!["d".to_owned(), "own".to_owned()];
    let turned = decide(&session.state, Command::ReorderDrafts { order }).unwrap();
    assert_eq!(ids(&turned.state), ["d", "own"]);
    let by = Origin::Owner;
    for all in [Command::ClearDrafts, Command::SendAllDrafts { by }] {
        assert_eq!(ids(&decide(&session.state, all).unwrap().state), ["d"]);
    }

    assert_eq!(session.ask(Ask::End), Ok(Some(Answer::Moved)));
    assert_eq!(session.ask(Ask::End), Ok(Some(Answer::Moved)));
    assert!(!session.state.is_held("d"));
    let remove = Command::RemoveDraft { id: "d".into() };
    let gone = decide(&session.state, remove).unwrap().state;
    assert_eq!(ids(&gone), ["own"]);
    // A repeat of the first command does not bring it back.
    let mut late = Kept {
        state: gone,
        known: session.known,
    };
    assert_eq!(late.ask(take("d", None)), Ok(Some(Answer::Moved)));
    assert_eq!(ids(&late.state), ["own"]);
}

#[test]
fn a_session_gives_away_only_what_was_copied() {
    let state = after([add("d")]);
    let scheduled = Ask::Give {
        draft: "c-d".into(),
        id: "d".into(),
        schedule: Some(at(1)),
        same_text: true,
    };
    let renamed = Ask::Give {
        draft: "c-d".into(),
        id: "older".into(),
        schedule: None,
        same_text: true,
    };
    for (ask, answer) in [
        (give("d", false), refused(Reason::Changed)),
        (scheduled, refused(Reason::Changed)),
        (renamed, refused(Reason::Changed)),
        (give("e", true), refused(Reason::Missing)),
        (Ask::Answer, refused(Reason::NeverTold)),
        (give("d", true), Some(Answer::Moved)),
    ] {
        let mut session = Kept::new(state.clone());
        assert_eq!(session.ask(ask.clone()), Ok(answer));
        let left = usize::from(answer != Some(Answer::Moved));
        assert_eq!(session.state.drafts.len(), left, "{ask:?}");
        // The first answer stays, whatever is asked.
        assert_eq!(session.ask(give("d", true)), Ok(answer));
        assert_eq!(session.ask(Ask::Answer), Ok(answer));
        assert_eq!(session.state.drafts.len(), left);
    }
    // One that may join a turn neither moves nor gets a lasting answer.
    let steer = Command::Steer {
        id: Some("d".into()),
        operation: "steer".into(),
    };
    let mut steered = Kept::new(decide(&state, steer).unwrap().state);
    assert_eq!(steered.ask(give("d", true)), Err(Refusal::Steered));
    assert_eq!(steered.known, None);
}

#[test]
fn a_session_that_takes_no_work_takes_no_draft() {
    let mut state = after([add("d")]);
    state.trash.closing = true;
    let mut closing = Kept::new(state);
    let answer = closing.ask(take("new", None));
    assert_eq!(answer, Ok(refused(Reason::Trashed)));
    let mut state = after([add("d")]);
    state.trash.moving = true;
    let answer = Kept::new(state).ask(give("d", true));
    assert_eq!(answer, Ok(refused(Reason::Reserved)));
    let mut called = after([]);
    called.identity.managed = true;
    let answer = Kept::new(called).ask(take("new", None));
    assert_eq!(answer, Err(Refusal::Controlled));
    let mut has = Kept::new(after([add("d")]));
    assert_eq!(has.ask(take("d", None)), Ok(refused(Reason::Present)));
}

fn offer(id: &str) -> Command {
    Command::OfferDraft {
        id: id.into(),
        transfer: "t".into(),
        to: "elsewhere".into(),
    }
}

fn ended(moved: bool) -> Command {
    let transfer = "t".into();
    Command::OfferEnded { transfer, moved }
}

fn due(id: &str, at_ms: i64) -> Command {
    let at_ms = Some(at_ms);
    Command::DraftDue {
        id: id.into(),
        at_ms,
    }
}

#[test]
fn a_timer_waits_for_the_move_and_then_goes_off_in_one_session() {
    let schedule = Command::ScheduleDraft {
        id: Some("d".into()),
        new: new("unused"),
        at_ms: NOW,
        delivery: Delivery::Queue,
        by: Origin::Owner,
    };
    let source = after([add("d"), schedule, offer("d"), offer("d"), due("d", NOW)]);
    assert!(source.is_offered("d") && source.queue.is_empty() && source.sent.is_none());
    // Not taken: it goes off here.
    let back = decide(&source, ended(false)).unwrap().state;
    assert!(back.held_drafts.is_empty() && back.drafts.is_empty());
    assert!(back.sent.is_some());
    // Taken: only there.
    let gone = decide(&source, ended(true)).unwrap().state;
    assert!(gone.drafts.is_empty() && gone.sent.is_none() && gone.queue.is_empty());
    let gone = decide(&gone, due("d", NOW)).unwrap().state;
    assert!(gone.sent.is_none());

    let mut target = Kept::new(after([]));
    let taken = target.ask(take("d", Some(at(NOW))));
    assert_eq!(taken, Ok(Some(Answer::Moved)));
    target.state = decide(&target.state, due("d", NOW)).unwrap().state;
    assert!(target.state.sent.is_none() && target.state.drafts.len() == 1);
    target.ask(Ask::End).unwrap();
    assert!(target.state.sent.is_some() && target.state.drafts.is_empty());
}

#[derive(Debug, Clone)]
enum Step {
    Offer,
    Take,
    /// Do as the target answered.
    Follow,
    End,
    Touch {
        source: bool,
        which: usize,
    },
    Trash {
        source: bool,
    },
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        3 => Just(Step::Offer),
        3 => Just(Step::Take),
        3 => Just(Step::Follow),
        2 => Just(Step::End),
        3 => (any::<bool>(), 0..6usize).prop_map(|(source, which)| Step::Touch { source, which }),
        1 => any::<bool>().prop_map(|source| Step::Trash { source }),
    ];
    proptest::collection::vec(step, 0..14)
}

/// The draft as something that can still be sent: anywhere but hidden or held.
fn free(state: &State) -> usize {
    let own = |id: &str| id == "d";
    let drafts = state
        .drafts
        .iter()
        .filter(|it| own(&it.id) && !state.is_held(&it.id));
    let queue = state.queue.iter().filter(|it| own(&it.id));
    let sent = state.sent.iter().filter(|sent| own(&sent.item.id));
    drafts.count() + queue.count() + sent.count()
}

struct Pair {
    source: State,
    target: Kept,
}

impl Pair {
    fn offered(&self) -> bool {
        self.source.is_offered("d")
    }

    fn follow(&mut self) {
        if !self.offered() {
            return;
        }
        let answer = self.target.ask(Ask::Answer).unwrap();
        let moved = answer == Some(Answer::Moved);
        self.source = decide(&self.source, ended(moved)).unwrap().state;
    }

    fn run(&mut self, step: &Step) {
        match step {
            Step::Offer if self.target.known.is_none() => {
                if let Ok(out) = decide(&self.source, offer("d")) {
                    self.source = out.state;
                }
            }
            // Nobody asks the target before the draft is offered.
            Step::Take if self.offered() => {
                self.target.ask(take("d", None)).unwrap();
            }
            Step::Follow => self.follow(),
            Step::End if !self.offered() => {
                self.target.ask(Ask::End).unwrap();
            }
            Step::Touch { source, which } => {
                let side = if *source {
                    &mut self.source
                } else {
                    &mut self.target.state
                };
                if let Ok(out) = decide(side, touches("d")[*which].clone()) {
                    *side = out.state;
                }
            }
            Step::Trash { source } => {
                let side = if *source {
                    &mut self.source
                } else {
                    &mut self.target.state
                };
                side.trash.closing = !side.trash.closing;
            }
            Step::Offer | Step::Take | Step::End => {}
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]

    /// Whatever stops between two steps, and whoever touches the draft: it is
    /// free in one session at most, and it is lost only if somebody removed it.
    #[test]
    fn a_moved_draft_is_free_in_one_session_at_most(steps in steps()) {
        let mut pair = Pair { source: after([add("d")]), target: Kept::new(after([])) };
        let mut removed = false;
        for step in &steps {
            let before = free(&pair.source) + free(&pair.target.state);
            pair.run(step);
            let now = free(&pair.source) + free(&pair.target.state);
            prop_assert!(now <= 1, "{step:?}");
            if matches!(step, Step::Touch { .. }) && now < before {
                removed = true;
            }
        }
        pair.follow();
        pair.target.ask(Ask::End).unwrap();
        prop_assert!(pair.source.held_drafts.is_empty());
        prop_assert!(pair.target.state.held_drafts.is_empty());
        let left = free(&pair.source) + free(&pair.target.state);
        prop_assert_eq!(left, usize::from(!removed));
    }
}
