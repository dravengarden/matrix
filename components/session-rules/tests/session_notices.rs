//! What becomes of a notice, whatever moves the queue and the prompts.

use std::collections::BTreeMap;

use matrix_session_rules::session::{
    Command, Context, Effect, Event, Facts, Identity, Input, Kind, LeaseAsk, New, NoticeRow,
    Origin, Refusal, Release, Session, State, Text,
};
use matrix_session_rules::work::{
    self, Answer, LeaseState, NoticeSource, NoticeState, Role, RoundState, Work, WorkKind,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, trash};
use proptest::prelude::*;

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;
/// A state, or an answer and the state that goes with it, and the revision.
type Said = (String, u64);

const OVER: NoticeState = NoticeState::Sent { turn_over: true };
const SENT: NoticeState = NoticeState::Sent { turn_over: false };

/// A session, the rows that its effects write, and all it said and sent.
struct World {
    state: State,
    rows: BTreeMap<String, NoticeRow>,
    leases: Vec<(Work, LeaseState)>,
    said: BTreeMap<String, Vec<Said>>,
    /// Message ID and epoch.
    sent: Vec<(String, u64)>,
    context: Context,
    open: bool,
    /// Message IDs that were used before.
    known: Vec<String>,
}

impl World {
    fn new() -> Self {
        Self {
            state: State::new(Identity::default(), Status::Running),
            rows: BTreeMap::new(),
            leases: Vec::new(),
            said: BTreeMap::new(),
            sent: Vec::new(),
            context: Context::Open,
            open: true,
            known: Vec::new(),
        }
    }

    /// Prompts wait for a person from here on.
    fn paused() -> Self {
        let mut world = Self::new();
        world.give(Command::Pause { on: true }).unwrap();
        world
    }

    fn give(&mut self, command: Command) -> Decided {
        let facts = Facts {
            prompts_held: false,
            open: self.open,
            unread: false,
            context: self.context.clone(),
            known: self.known.clone(),
        };
        let input = Input { facts, command };
        let decided = Session::decide(&self.state, input, Now::from_unix_ms(1_000))?;
        self.state = decided.state.clone();
        for effect in &decided.effects {
            match effect {
                Effect::Notice { notice, row } => {
                    self.rows.insert(notice.clone(), *row);
                }
                Effect::Lease { work, state } => self.leases.push((work.clone(), *state)),
                Effect::Send { cmid, epoch, .. } => {
                    self.sent.push((cmid.clone().unwrap_or_default(), *epoch));
                }
                _ => {}
            }
        }
        // A session goes back to the Hub only when it has no open notice. So each
        // one that can still leave has to be among them.
        for (notice, row) in &self.rows {
            let leaves = matches!(row.state, NoticeState::Waiting | NoticeState::Sending);
            let open = self.state.notices.iter().any(|told| told.notice == *notice);
            assert!(!leaves || open, "{notice} is forgotten as {:?}", row.state);
        }
        for event in &decided.events {
            let (notice, said) = match event {
                Event::NoticeAnswered {
                    notice,
                    answer,
                    revision,
                } => (notice, (format!("{answer:?}"), *revision)),
                Event::NoticeChanged {
                    notice,
                    state,
                    revision,
                    ..
                } => (notice, (format!("{state:?}"), *revision)),
                _ => continue,
            };
            self.said.entry(notice.clone()).or_default().push(said);
        }
        Ok(decided)
    }

    fn tell_of(&mut self, notice: &str, clear_generation: Option<u64>) -> Decided {
        let work = call(notice);
        let lease = self.leases.iter().rev().find(|(one, _)| *one == work);
        let lease = lease.map_or(LeaseState::Unknown, |(_, state)| *state);
        self.give(Command::Tell {
            notice: notice.into(),
            source: NoticeSource::ManagedCall,
            clear_generation,
            ends: Some((work, lease)),
            reports: true,
            stored: self.rows.get(notice).copied(),
        })
    }

    fn tell(&mut self, notice: &str) {
        self.tell_of(notice, Some(0)).unwrap();
    }

    fn untell(&mut self, notice: &str) {
        self.give(Command::Untell {
            notice: notice.into(),
            reports: true,
            stored: self.rows.get(notice).copied(),
        })
        .unwrap();
    }

    fn back(&mut self, epoch: u64) -> Decided {
        self.give(Command::Returned {
            epoch,
            keeps_request: true,
            passes: true,
            reason: None,
        })
    }

    /// What was said about a notice since the last question.
    fn said(&mut self, notice: &str) -> Vec<Said> {
        self.said.remove(notice).unwrap_or_default()
    }

    fn row(&self, notice: &str) -> NoticeState {
        self.rows[notice].state
    }

    fn queued(&self) -> Vec<&str> {
        self.state.queue.iter().map(|item| &*item.id).collect()
    }
}

fn call(id: &str) -> Work {
    let (kind, id) = (WorkKind::Call, id.to_owned());
    Work { kind, id }
}

fn said(what: impl std::fmt::Debug, revision: u64) -> Said {
    (format!("{what:?}"), revision)
}

fn prompt(id: &str) -> Command {
    Command::Submit {
        new: New {
            id: id.into(),
            cmid: Some(format!("c-{id}")),
            kind: Kind::Prompt,
            text: Text::Given,
        },
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    }
}

fn reserve() -> Command {
    Command::Reserve {
        operation: "op".into(),
        changing: false,
        orchestrated: false,
        system: false,
        background: false,
    }
}

fn release(to: Release) -> Command {
    let operation = "op".into();
    Command::Release { operation, to }
}

#[test]
fn a_notice_is_told_once_and_each_step_is_reported_once() {
    let mut world = World::new();
    world.tell("a");
    let sending = [said(Answer::Queued, 1), said(NoticeState::Sending, 2)];
    assert_eq!(world.said("a"), sending);
    // Told again, it says nothing: the word on its state may be on its way.
    world.tell("a");
    assert_eq!(world.said("a"), []);
    world
        .give(Command::Delivered {
            epoch: 1,
            from_seq: None,
        })
        .unwrap();
    assert_eq!(world.said("a"), [said(SENT, 3)]);
    world.give(Command::Over { epoch: Some(1) }).unwrap();
    assert_eq!(world.said("a"), [said(OVER, 4)]);
    world.tell("a");
    assert_eq!((world.said("a"), world.sent.len()), (vec![], 1));
    assert!(world.state.notices.is_empty(), "the state does not grow");
    assert_eq!(world.leases, [(call("a"), LeaseState::Ended)]);
}

#[test]
fn a_notice_that_did_not_leave_waits_and_leaves_again_by_itself() {
    let mut world = World::new();
    world.tell("a");
    for epoch in 1..3 {
        world.back(epoch).unwrap();
        world.said("a");
        assert_eq!(world.row("a"), NoticeState::Waiting);
        let by = matrix_session_rules::queue::Drain::Retry;
        world
            .give(Command::Drain {
                by,
                row: None,
                revive: false,
            })
            .unwrap();
        assert_eq!(world.row("a"), NoticeState::Sending);
    }
    assert_eq!(world.rows["a"].revision, 6);
}

#[test]
fn an_untell_that_comes_first_counts() {
    let mut world = World::new();
    world.untell("a");
    assert_eq!(world.said("a"), [said(Answer::Withdrawn, 1)]);
    world.tell("a");
    assert_eq!(world.said("a"), [said(Answer::Withdrawn, 1)]);
    assert_eq!((world.queued().len(), world.sent.len()), (0, 0));
}

#[test]
fn a_notice_that_waits_is_taken_back_and_the_next_one_leaves() {
    let mut world = World::paused();
    world.tell("a");
    world.tell("b");
    world.said("a");
    world.give(Command::Pause { on: false }).unwrap();
    world
        .give(Command::Delivered {
            epoch: 1,
            from_seq: None,
        })
        .unwrap();
    world.said("a");
    world.untell("b");
    assert_eq!(
        world.said("b"),
        [said(Answer::Queued, 1), said(Answer::Withdrawn, 2)]
    );
    world.untell("a");
    assert_eq!(world.said("a"), [said(Answer::Late, 3)]);
    world.give(Command::Over { epoch: Some(1) }).unwrap();
    assert_eq!(world.said("a"), [said(OVER, 4)]);
    assert_eq!(world.sent.len(), 1);
}

/// The one that took it back hears `late` first, and `withdrawn` when the notice
/// comes back.
#[test]
fn a_late_untell_holds_when_the_notice_comes_back() {
    let mut world = World::new();
    world.tell("a");
    world.untell("a");
    world.said("a");
    world.back(1).unwrap();
    assert_eq!(world.said("a"), [said(NoticeState::Withdrawn, 3)]);
    assert!(world.queued().is_empty());

    // Also when nobody knew for a while, and when its turn seemed over.
    world.tell("b");
    world.give(Command::Unconfirmed { epoch: 2 }).unwrap();
    world.untell("b");
    world.said("b");
    world.back(2).unwrap();
    assert_eq!(world.said("b"), [said(NoticeState::Withdrawn, 4)]);

    world.tell("c");
    world
        .give(Command::Delivered {
            epoch: 3,
            from_seq: None,
        })
        .unwrap();
    world.give(Command::Over { epoch: Some(3) }).unwrap();
    for (name, untold) in [("c", true), ("d", false)] {
        if name == "d" {
            world.tell("d");
            world
                .give(Command::Delivered {
                    epoch: 4,
                    from_seq: None,
                })
                .unwrap();
            world.give(Command::Over { epoch: Some(4) }).unwrap();
        } else {
            world.untell("c");
        }
        world.said(name);
        world
            .give(Command::CameBack {
                epoch: if untold { 3 } else { 4 },
                new: New {
                    id: format!("again-{name}"),
                    cmid: Some(name.into()),
                    kind: Kind::Notice,
                    text: Text::Given,
                },
                origin: None,
                by: None,
                parked: false,
                stored: world.rows.get(name).copied(),
            })
            .unwrap();
        let (state, waits) = if untold {
            (NoticeState::Withdrawn, 0)
        } else {
            (NoticeState::Waiting, 1)
        };
        assert_eq!(world.said(name), [said(state, 5)], "{name}");
        assert_eq!(world.queued().len(), waits, "{name}");
    }
}

#[test]
fn nobody_sends_an_unconfirmed_notice_again() {
    let mut world = World::new();
    world.tell("a");
    world.give(Command::Unconfirmed { epoch: 1 }).unwrap();
    let unconfirmed = said(NoticeState::Unconfirmed, 3);
    assert_eq!(world.said("a").pop(), Some(unconfirmed));
    world
        .give(Command::NoTrace {
            epoch: 1,
            own: vec!["a".into()],
            absent: vec!["a".into()],
        })
        .unwrap();
    assert_eq!(world.said("a"), [], "it stays unconfirmed as a draft");
    world.tell("a");
    assert_eq!((world.state.drafts.len(), world.sent.len()), (1, 1));
    assert!(world.state.notices.is_empty());
}

/// The end of a turn may be heard before the word that its prompt arrived.
#[test]
fn the_turn_is_over_only_for_a_notice_that_arrived() {
    let mut world = World::new();
    world.tell("a");
    world.said("a");
    world.give(Command::Over { epoch: Some(1) }).unwrap();
    assert_eq!(world.said("a"), []);
    world
        .give(Command::Delivered {
            epoch: 1,
            from_seq: None,
        })
        .unwrap();
    assert_eq!(world.said("a"), [said(OVER, 3)]);
}

#[test]
fn a_notice_that_joins_the_turn_is_over_with_it() {
    for (delivered, untold) in [(true, false), (true, true), (false, false), (false, true)] {
        let case = format!("{delivered} {untold}");
        let mut world = World::new();
        world.give(prompt("p")).unwrap();
        world
            .give(Command::Delivered {
                epoch: 1,
                from_seq: None,
            })
            .unwrap();
        world.tell("a");
        let (id, operation) = (Some("a".into()), "steer".to_owned());
        world.give(Command::Steer { id, operation }).unwrap();
        assert_eq!(world.row("a"), NoticeState::Sending, "{case}");
        world.said("a");
        if untold {
            world.untell("a");
            assert_eq!(world.said("a"), [said(Answer::Late, 2)], "{case}");
        }
        let operation = "steer".into();
        world
            .give(Command::Steered {
                operation,
                delivered,
            })
            .unwrap();
        let expected = match (delivered, untold) {
            (true, _) => SENT,
            (false, true) => NoticeState::Withdrawn,
            (false, false) => NoticeState::Waiting,
        };
        assert_eq!(world.said("a"), [said(expected, 3)], "{case}");
        world.give(Command::Over { epoch: Some(1) }).unwrap();
        let sent = usize::from(!delivered && !untold);
        assert_eq!(world.sent.len(), 1 + sent, "{case}");
        if delivered {
            assert_eq!(world.said("a"), [said(OVER, 4)], "{case}");
        }
    }
}

#[test]
fn what_a_person_removes_or_rewrites_is_withdrawn() {
    let id = || "a".to_owned();
    let by = Origin::Owner;
    let ways = [
        Command::RemoveQueued { id: id() },
        Command::ClearQueue,
        Command::EditQueued {
            id: id(),
            text: Text::Given,
            by: by.clone(),
        },
        Command::EditQueued {
            id: id(),
            text: Text::Empty,
            by: by.clone(),
        },
        Command::QueuedToDraft { id: id(), by },
    ];
    for way in ways {
        let mut world = World::paused();
        world.tell("a");
        world.said("a");
        world.give(way.clone()).unwrap();
        assert_eq!(
            world.said("a"),
            [said(NoticeState::Withdrawn, 2)],
            "{way:?}"
        );
    }
}

#[test]
fn a_clear_drops_the_notices_of_the_old_conversation() {
    let mut world = World::paused();
    world.tell("a");
    world.said("a");
    world.give(prompt("p")).unwrap();
    world.give(Command::Cleared { generation: 1 }).unwrap();
    assert_eq!(world.said("a"), [said(NoticeState::Dropped, 2)]);
    assert_eq!(world.queued(), ["p"], "what somebody wrote stays");
    // An untell that crossed it learns that it was not sent.
    world.untell("a");
    assert_eq!(world.said("a"), [said(Answer::Withdrawn, 2)]);

    world.tell("b");
    assert_eq!(world.said("b"), [said(Answer::Cleared, 1)]);
    assert_eq!(world.leases.last(), Some(&(call("b"), LeaseState::Ended)));
    // Passed on from another session, it belongs to the conversation as it is.
    world.tell_of("c", None).unwrap();
    assert_eq!(world.queued(), ["p", "c"]);
}

/// The first one is on its way when the conversation is cleared.
#[test]
fn a_notice_that_comes_back_after_a_clear_is_dropped() {
    let mut world = World::new();
    world.tell("a");
    world.give(Command::Cleared { generation: 1 }).unwrap();
    world.said("a");
    world.back(1).unwrap();
    assert_eq!(world.said("a"), [said(NoticeState::Dropped, 3)]);
    assert!(world.queued().is_empty());
}

#[test]
fn a_reserved_session_takes_no_notice_but_gives_one_back() {
    let mut world = World::paused();
    world.tell("a");
    // The library reserves a session that is not busy.
    world.give(reserve()).unwrap();
    let refused = world.tell_of("b", Some(0)).unwrap_err();
    assert_eq!(refused, Refusal::Work(work::Refusal::Reserved));
    assert!(!world.rows.contains_key("b"), "a refusal is not stored");
    world.untell("a");
    assert_eq!(world.said("a").pop(), Some(said(Answer::Withdrawn, 2)));
    let (at_ms, with) = (1_000, None);
    world.give(release(Release::Trash { at_ms, with })).unwrap();
    world.give(Command::Pause { on: false }).unwrap();

    world.tell("b");
    world.tell("c");
    assert_eq!(world.said("b"), [said(Answer::Queued, 1)]);
    world.untell("c");
    assert_eq!(world.said("c").pop(), Some(said(Answer::Withdrawn, 2)));
    assert!(world.sent.is_empty(), "nothing leaves from the Trash");
    world.give(reserve()).unwrap();
    world.give(release(Release::Restore)).unwrap();
    let by = matrix_session_rules::queue::Drain::Automatic;
    world
        .give(Command::Drain {
            by,
            row: None,
            revive: true,
        })
        .unwrap();
    // The restore keeps it as a draft, and its sender hears that it was not sent.
    assert!(world.sent.is_empty() && world.queued().is_empty());
    assert_eq!(world.said("b").pop(), Some(said(NoticeState::Withdrawn, 2)));
}

#[test]
fn a_session_that_another_took_over_holds_a_notice() {
    let mut world = World::new();
    world.context = Context::TakenOver;
    world.tell("a");
    assert_eq!(world.said("a"), [said(Answer::Queued, 1)]);
    assert!(world.sent.is_empty());
    world.untell("a");
    assert_eq!(world.said("a"), [said(Answer::Withdrawn, 2)]);
}

/// It left before the actor had the session.
#[test]
fn a_notice_whose_message_id_was_used_is_not_told() {
    let mut world = World::new();
    world.known.push("a".into());
    world.tell("a");
    assert_eq!(world.said("a"), [said(NoticeState::Unconfirmed, 1)]);
    world.tell("a");
    assert_eq!((world.said("a"), world.sent.len()), (vec![], 0));
}

/// The Hub kept no account of a prompt that came with the session.
#[test]
fn a_prompt_from_before_the_move_is_taken_back_and_never_called_unsent() {
    // It was sent long ago.
    let mut world = World::new();
    world.known.push("c-a".into());
    world.untell("c-a");
    assert_eq!(world.said("c-a"), [said(Answer::Late, 1)]);
    assert_eq!(world.row("c-a"), NoticeState::Unconfirmed);

    // It waits. The Hub gave it another ID than its message.
    let mut world = World::paused();
    world.give(prompt("a")).unwrap();
    world.give(prompt("b")).unwrap();
    world.untell("c-a");
    assert_eq!(world.said("c-a"), [said(Answer::Withdrawn, 2)]);
    assert_eq!(world.queued(), ["b"]);
    world.untell("c-a");
    assert_eq!(world.said("c-a"), [said(Answer::Withdrawn, 2)]);

    // It is on its way, and certainly comes back.
    let mut world = World::new();
    world.give(prompt("a")).unwrap();
    world.untell("c-a");
    assert_eq!(world.said("c-a")[0], said(NoticeState::Sending, 2));
    world.back(1).unwrap();
    assert_eq!(world.row("c-a"), NoticeState::Withdrawn);
    assert!(world.queued().is_empty() && world.sent.len() == 1);
}

/// The old way to tell was a call, and nobody was told by message.
#[test]
fn whoever_asks_by_message_for_the_first_time_hears_the_state() {
    let mut world = World::paused();
    world
        .give(Command::Tell {
            notice: "a".into(),
            source: NoticeSource::Workflow,
            clear_generation: Some(0),
            ends: None,
            reports: false,
            stored: None,
        })
        .unwrap();
    world.said("a");
    world.tell("a");
    assert_eq!(world.said("a"), [said(NoticeState::Waiting, 2)]);
    world.tell("a");
    assert_eq!(world.said("a"), []);
    assert_eq!(world.queued(), ["a"]);
}

/// The one who tells it does not wait for the answer to end the lease.
#[test]
fn a_lease_ends_with_its_notice_also_when_that_was_taken_back() {
    let mut world = World::new();
    let ask = LeaseAsk::Grant {
        role: Role::Owner,
        deadline_ms: 9_000,
    };
    let (work, stored) = (call("a"), LeaseState::Unknown);
    world.give(Command::Lease { work, ask, stored }).unwrap();
    world.untell("a");
    assert!(world.state.has_work());
    world.tell("a");
    assert!(!world.state.has_leases());
    assert_eq!(world.leases.last(), Some(&(call("a"), LeaseState::Ended)));
}

/// The rows of a call's one prompt, as the caller reads them.
fn round(world: &World) -> RoundState {
    world.rows["m-a"].round()
}

fn leased() -> World {
    let mut world = World::new();
    world.state.identity.managed = true;
    let ask = LeaseAsk::Grant {
        role: Role::Participant,
        deadline_ms: 9_000,
    };
    let (work, stored) = (call("a"), LeaseState::Unknown);
    world.give(Command::Lease { work, ask, stored }).unwrap();
    world
}

impl World {
    fn round(&mut self) -> Decided {
        self.give(Command::Round {
            call: "a".into(),
            cmid: "m-a".into(),
            stored: self.rows.get("m-a").copied(),
        })
    }

    fn drop_round(&mut self) {
        let stored = self.rows.get("m-a").copied();
        let cmid = "m-a".into();
        self.give(Command::Drop { cmid, stored }).unwrap();
    }
}

#[test]
fn a_call_has_one_prompt_and_needs_its_lease() {
    let refused = World::new().round().unwrap_err();
    assert_eq!(refused, Refusal::Work(work::Refusal::NoLease));

    let mut world = leased();
    world.round().unwrap();
    assert_eq!(world.said("m-a")[0], said(Answer::Queued, 1));
    assert_eq!(round(&world), RoundState::Sending);
    let from_seq = Some(7);
    world
        .give(Command::Delivered { epoch: 1, from_seq })
        .unwrap();
    assert_eq!(round(&world), RoundState::Started { from_seq: 7 });
    world.give(Command::Over { epoch: Some(1) }).unwrap();
    assert_eq!(round(&world), RoundState::Started { from_seq: 7 });
    world.said("m-a");
    world.round().unwrap();
    world.drop_round();
    assert_eq!(world.said("m-a"), [said(Answer::Late, 4)]);
    assert_eq!(world.sent.len(), 1);
}

#[test]
fn a_call_that_takes_its_prompt_back_never_starts() {
    // Before the prompt, while it waits, and when it comes back.
    for case in 0..3 {
        let mut world = leased();
        match case {
            0 => {}
            1 => {
                world.open = false;
                world.round().unwrap();
            }
            _ => {
                world.round().unwrap();
            }
        }
        world.drop_round();
        if case == 2 {
            assert_eq!(round(&world), RoundState::Sending);
            world.back(1).unwrap();
        }
        assert_eq!(round(&world), RoundState::NeverStarted, "{case}");
        world.open = true;
        world.round().unwrap();
        assert!(world.queued().is_empty(), "{case}");
        assert_eq!(world.sent.len(), usize::from(case == 2), "{case}");
    }
}

/// Without the first row of its turn, an earlier answer could be taken for it.
#[test]
fn a_prompt_that_arrived_without_a_place_in_the_transcript_is_unconfirmed() {
    let mut world = leased();
    world.round().unwrap();
    world.give(Command::Unconfirmed { epoch: 1 }).unwrap();
    let unconfirmed = RoundState::Unconfirmed { from_seq: None };
    assert_eq!(round(&world), unconfirmed);
    let from_seq = None;
    world
        .give(Command::Delivered { epoch: 1, from_seq })
        .unwrap();
    assert_eq!(round(&world), unconfirmed);
    world.round().unwrap();
    assert_eq!(world.sent.len(), 1);
}

/// A Clear ends no call: its prompt still leaves.
#[test]
fn a_clear_leaves_the_prompt_of_a_call() {
    let mut world = leased();
    world.open = false;
    world.round().unwrap();
    world.give(Command::Cleared { generation: 1 }).unwrap();
    assert_eq!(round(&world), RoundState::Waiting);
}

#[derive(Debug, Clone)]
enum Step {
    Tell(usize),
    Untell(usize),
    Prompt,
    Back,
    Delivered,
    Unconfirmed,
    NoTrace,
    Over,
    Pause(bool),
    Clear,
    Remove,
    Steer,
    Steered(bool),
    Drain,
    Open(bool),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (0..4_usize).prop_map(Step::Tell),
        2 => (0..4_usize).prop_map(Step::Untell),
        1 => Just(Step::Prompt),
        2 => Just(Step::Back),
        3 => Just(Step::Delivered),
        1 => Just(Step::Unconfirmed),
        1 => Just(Step::NoTrace),
        3 => Just(Step::Over),
        1 => any::<bool>().prop_map(Step::Pause),
        1 => Just(Step::Clear),
        1 => Just(Step::Remove),
        1 => Just(Step::Steer),
        1 => any::<bool>().prop_map(Step::Steered),
        2 => Just(Step::Drain),
        1 => any::<bool>().prop_map(Step::Open),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    /// Whatever happens: a notice leaves again only after it certainly did not
    /// arrive, never after it was taken back, and what the session says is
    /// always the state of the row, with a revision of its own.
    #[test]
    fn no_order_tells_a_notice_twice(steps in prop::collection::vec(step(), 1..80)) {
        let mut world = World::new();
        let (mut prompts, mut generation) = (0, 0);
        // Those that certainly did not arrive the last time.
        let mut returned: Vec<String> = Vec::new();
        let mut untold: Vec<String> = Vec::new();
        for step in steps {
            let sent = world.sent.len();
            let before = world.rows.clone();
            let epoch = world.state.sent.as_ref().map(|sent| sent.epoch);
            let on_its_way = world.state.sent.as_ref().and_then(|sent| sent.item.cmid.clone());
            let decided = match &step {
                Step::Tell(n) => world.tell_of(&format!("n{n}"), Some(generation)),
                Step::Untell(n) => {
                    world.untell(&format!("n{n}"));
                    untold.push(format!("n{n}"));
                    continue;
                }
                Step::Prompt => {
                    prompts += 1;
                    world.give(prompt(&format!("p{prompts}")))
                }
                Step::Back => {
                    let decided = world.back(epoch.unwrap_or(0));
                    if decided.is_ok() {
                        returned.extend(on_its_way);
                    }
                    decided
                }
                Step::Delivered => world.give(Command::Delivered { epoch: epoch.unwrap_or(0), from_seq: None }),
                Step::Unconfirmed => world.give(Command::Unconfirmed { epoch: epoch.unwrap_or(0) }),
                Step::NoTrace => world.give(Command::NoTrace {
                    epoch: epoch.unwrap_or(0),
                    own: on_its_way.iter().cloned().collect(),
                    absent: on_its_way.into_iter().collect(),
                    }),
                Step::Over => world.give(Command::Over { epoch }),
                Step::Pause(on) => world.give(Command::Pause { on: *on }),
                Step::Clear => {
                    generation += 1;
                    world.give(Command::Cleared { generation })
                }
                Step::Remove => {
                    let id = world.queued().first().map(|id| (*id).to_owned());
                    world.give(Command::RemoveQueued { id: id.unwrap_or_default() })
                }
                Step::Steer => {
                    let id = world.queued().last().map(|id| (*id).to_owned());
                    let operation = "steer".to_owned();
                    world.give(Command::Steer { id: Some(id.unwrap_or_default()), operation })
                }
                Step::Steered(delivered) => {
                    let (operation, delivered) = ("steer".to_owned(), *delivered);
                    world.give(Command::Steered { operation, delivered })
                }
                Step::Drain => world.give(Command::Drain {
                    by: matrix_session_rules::queue::Drain::Automatic,
                    row: None,
                    revive: false,
                }),
                Step::Open(open) => {
                    world.open = *open;
                    continue;
                }
            };
            prop_assert!(decided.is_ok() || world.rows == before, "{step:?}");
            for (cmid, _) in &world.sent[sent..] {
                prop_assert!(!untold.contains(cmid), "{cmid} was taken back");
                let earlier = world.sent[..sent].iter().any(|(old, _)| old == cmid);
                let back = returned.iter().position(|old| old == cmid);
                prop_assert_eq!(earlier, back.is_some(), "{} left twice", cmid);
                if let Some(at) = back {
                    returned.remove(at);
                }
            }
            for (notice, row) in &world.rows {
                let old = before.get(notice);
                let changed = old.is_none_or(|old| old.state != row.state);
                if let Some(old) = old {
                    prop_assert_eq!(changed, row.revision > old.revision, "{}", notice);
                }
                let told = world.state.notices.iter().find(|told| told.notice == *notice);
                if let Some(told) = told {
                    prop_assert_eq!(told.row, *row, "{}", notice);
                }
                let waits = world.queued().contains(&notice.as_str());
                let open = matches!(row.state, NoticeState::Waiting | NoticeState::Sending);
                prop_assert!(told.is_some() || !open, "{notice} is forgotten");
                prop_assert!(!waits || open, "{notice} waits and is {row:?}");
                let last = world.said.get(notice).and_then(|all| {
                    all.iter().rev().find(|(what, _)| what != "Late")
                });
                if let Some((_, revision)) = last {
                    prop_assert_eq!(*revision, row.revision, "{} {:?}", notice, world.said);
                }
            }
        }
    }
}

/// Its draft is a new text without the message ID, so the notice counts as taken back
/// and not as one that may have arrived, whatever the session hears first.
#[test]
fn a_notice_that_a_restore_makes_a_draft_is_withdrawn() {
    for first in [Command::KeepMissed, Command::Pause { on: true }] {
        let mut world = World::paused();
        world.tell("a");
        world.state.in_trash(trash::State {
            trashed: Some(trash::Trashed {
                at_ms: 1,
                with: None,
            }),
            ..trash::State::default()
        });
        world.give(Command::KeepMissed).unwrap();
        assert_eq!(world.row("a"), NoticeState::Waiting);

        world.state.in_trash(trash::State::default());
        world.give(first).unwrap();
        assert_eq!(world.row("a"), NoticeState::Withdrawn);
        assert!(world.state.queue.is_empty());
        let drafts = &world.state.drafts;
        let drafts: Vec<_> = drafts.iter().map(|it| (&*it.id, &it.cmid)).collect();
        assert_eq!(drafts, [("a", &None)]);

        // Nor does it come again, or leave by itself.
        world.tell("a");
        world.give(Command::Pause { on: false }).unwrap();
        assert!(world.state.queue.is_empty() && world.sent.is_empty());
        assert_eq!(world.state.drafts.len(), 1);
    }
}
