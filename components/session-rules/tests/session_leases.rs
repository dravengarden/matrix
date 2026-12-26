//! What the session promises to those who work for it.

use matrix_session_rules::session::{
    Command, Context, Effect, Event, Facts, Identity, Input, LeaseAsk, LeaseStage, Refusal,
    Release, Session, State,
};
use matrix_session_rules::work::{self, LeaseState, Role, Work, WorkKind};
use matrix_session_rules::{Now, Outcome, Rules, Status, trash};
use proptest::prelude::*;

const DEADLINE: i64 = 2_000;

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn call(id: &str) -> Work {
    let (kind, id) = (WorkKind::Call, id.to_owned());
    Work { kind, id }
}

const fn grant(deadline_ms: i64) -> LeaseAsk {
    let role = Role::Owner;
    LeaseAsk::Grant { role, deadline_ms }
}

/// A session and the rows that its effects write.
struct World {
    state: State,
    rows: Vec<(Work, LeaseState)>,
    now: i64,
}

impl World {
    fn new() -> Self {
        let (state, rows) = (State::new(Identity::default(), Status::Exited), Vec::new());
        let now = 1_000;
        Self { state, rows, now }
    }

    fn row(&self, work: &Work) -> LeaseState {
        let row = self.rows.iter().find(|(one, _)| one == work);
        row.map_or(LeaseState::Unknown, |(_, state)| *state)
    }

    fn give(&mut self, command: Command) -> Decided {
        let context = Context::Open;
        let facts = Facts {
            prompts_held: false,
            open: true,
            unread: false,
            context,
            known: Vec::new(),
        };
        let now = Now::from_unix_ms(self.now);
        let decided = Session::decide(&self.state, Input { facts, command }, now)?;
        self.state = decided.state.clone();
        for effect in &decided.effects {
            if let Effect::Lease { work, state } = effect {
                self.rows.retain(|(one, _)| one != work);
                self.rows.push((work.clone(), *state));
            }
        }
        Ok(decided)
    }

    fn ask(&mut self, id: &str, ask: LeaseAsk) -> Result<Option<LeaseState>, Refusal> {
        let work = call(id);
        let stored = self.row(&work);
        let decided = self.give(Command::Lease { work, ask, stored })?;
        Ok(decided.events.iter().find_map(|event| match event {
            Event::Lease { state, .. } => Some(*state),
            _ => None,
        }))
    }

    fn reserve(&mut self) -> Decided {
        self.give(Command::Reserve {
            operation: "op".into(),
            changing: false,
            orchestrated: false,
            system: false,
            background: false,
        })
    }

    fn trash(&mut self) {
        self.reserve().unwrap();
        let (at_ms, with) = (self.now, None);
        self.give(Command::Release {
            operation: "op".into(),
            to: Release::Trash { at_ms, with },
        })
        .unwrap();
    }
}

#[test]
fn a_lease_is_granted_kept_cleaned_up_and_ended() {
    let mut world = World::new();
    let decided = world.give(Command::Lease {
        work: call("a"),
        ask: grant(DEADLINE),
        stored: LeaseState::Unknown,
    });
    let (work, at_ms) = (call("a"), DEADLINE);
    let wake = Effect::WakeLease { work, at_ms };
    assert!(decided.unwrap().effects.contains(&wake));
    let steps = [
        (grant(9_000), LeaseState::Granted),
        (LeaseAsk::Keep, LeaseState::Kept),
        (LeaseAsk::Keep, LeaseState::Kept),
        (grant(9_000), LeaseState::Kept),
        (LeaseAsk::Cleanup, LeaseState::Cleanup),
        (LeaseAsk::Keep, LeaseState::Cleanup),
        (LeaseAsk::End, LeaseState::Ended),
        (LeaseAsk::Cleanup, LeaseState::Ended),
        (LeaseAsk::Keep, LeaseState::Ended),
        (grant(9_000), LeaseState::Ended),
    ];
    for (ask, expected) in steps {
        assert_eq!(world.ask("a", ask), Ok(Some(expected)), "{ask:?}");
        assert_eq!(world.row(&call("a")), expected, "{ask:?}");
    }
    assert!(!world.state.has_leases());
}

#[test]
fn work_that_was_not_recorded_in_time_never_starts() {
    let mut world = World::new();
    world.ask("a", grant(DEADLINE)).unwrap();
    assert_eq!(world.ask("a", LeaseAsk::Due), Ok(None), "too early");
    assert!(world.state.has_work());
    world.now = DEADLINE;
    // The wake is late, and the work asks first.
    assert_eq!(world.ask("a", LeaseAsk::Keep), Ok(Some(LeaseState::Ended)));

    let mut world = World::new();
    world.ask("a", grant(DEADLINE)).unwrap();
    world.ask("b", grant(DEADLINE)).unwrap();
    world.ask("b", LeaseAsk::Keep).unwrap();
    world.now = DEADLINE;
    assert_eq!(world.ask("a", LeaseAsk::Due), Ok(Some(LeaseState::Ended)));
    assert_eq!(world.ask("b", LeaseAsk::Due), Ok(None), "it was kept");
    assert_eq!(world.state.leases.len(), 1);
    assert_eq!(
        world.ask("c", grant(DEADLINE)),
        Ok(Some(LeaseState::Ended)),
        "asked for too late"
    );
}

#[test]
fn an_end_that_comes_first_counts() {
    let mut world = World::new();
    assert_eq!(world.ask("a", LeaseAsk::End), Ok(Some(LeaseState::Ended)));
    assert_eq!(world.ask("a", grant(DEADLINE)), Ok(Some(LeaseState::Ended)));
    assert!(!world.state.has_leases());
}

#[test]
fn only_work_that_has_a_lease_can_be_kept() {
    let mut world = World::new();
    let refused = Err(Refusal::Work(work::Refusal::NoLease));
    for ask in [LeaseAsk::Keep, LeaseAsk::Cleanup] {
        assert_eq!(world.ask("a", ask), refused, "{ask:?}");
    }
    assert!(world.rows.is_empty(), "a refusal is not stored");
}

#[test]
fn a_session_with_work_stays_out_of_the_trash() {
    let mut world = World::new();
    let stays = Err(Refusal::Stays(trash::Refusal::Background));
    world.ask("a", grant(DEADLINE)).unwrap();
    assert_eq!(world.reserve(), stays);
    world.ask("a", LeaseAsk::Keep).unwrap();
    assert_eq!(world.reserve(), stays);
    world.ask("a", LeaseAsk::Cleanup).unwrap();
    world.trash();
    assert!(world.state.has_leases(), "it is not purged yet");
    assert_eq!(world.ask("a", LeaseAsk::End), Ok(Some(LeaseState::Ended)));
    assert!(!world.state.has_leases());
}

#[test]
fn a_session_on_its_way_out_takes_no_new_work() {
    let refused = |world: &mut World| match world.ask("new", grant(DEADLINE)) {
        Err(Refusal::Work(refusal)) => refusal,
        other => panic!("{other:?}"),
    };
    let mut world = World::new();
    world.reserve().unwrap();
    assert_eq!(refused(&mut world), work::Refusal::Reserved);
    world
        .give(Command::Release {
            operation: "op".into(),
            to: Release::GiveUp,
        })
        .unwrap();
    // The refusal is not stored, so the same work can ask again.
    assert_eq!(
        world.ask("new", grant(DEADLINE)),
        Ok(Some(LeaseState::Granted))
    );

    let mut world = World::new();
    world.trash();
    assert_eq!(refused(&mut world), work::Refusal::Trashed);
    world.give(Command::Close { on: true }).unwrap();
    assert_eq!(refused(&mut world), work::Refusal::Closing);
}

fn any_ask() -> impl Strategy<Value = LeaseAsk> {
    prop_oneof![
        (0_i64..4_000).prop_map(grant),
        Just(LeaseAsk::Keep),
        Just(LeaseAsk::Cleanup),
        Just(LeaseAsk::End),
        Just(LeaseAsk::Due),
    ]
}

proptest! {
    /// In any order, with any repeats and at any time.
    #[test]
    fn a_lease_only_goes_forward(
        steps in prop::collection::vec((0_usize..3, any_ask(), 0_i64..400), 1..60)
    ) {
        let order = [
            LeaseState::Unknown,
            LeaseState::Granted,
            LeaseState::Kept,
            LeaseState::Cleanup,
            LeaseState::Ended,
        ];
        let rank = |state| order.iter().position(|one| *one == state).unwrap();
        let mut world = World::new();
        for (which, ask, later) in steps {
            world.now += later;
            let id = ["a", "b", "c"][which];
            let before = world.row(&call(id));
            let leases = world.state.leases.clone();
            let answer = world.ask(id, ask);
            let after = world.row(&call(id));
            prop_assert!(rank(before) <= rank(after));
            if let Ok(Some(answer)) = answer {
                prop_assert_eq!(answer, after, "the answer is what is stored");
            } else {
                prop_assert_eq!(&leases, &world.state.leases);
            }
            // The state has exactly the open rows.
            for lease in &world.state.leases {
                let stage = match lease.stage {
                    LeaseStage::Granted { .. } => LeaseState::Granted,
                    LeaseStage::Kept => LeaseState::Kept,
                    LeaseStage::Cleanup => LeaseState::Cleanup,
                };
                prop_assert_eq!(world.row(&lease.work), stage);
            }
            let open = |state| !matches!(state, LeaseState::Ended | LeaseState::Unknown);
            let rows = world.rows.iter().filter(|(_, state)| open(*state)).count();
            prop_assert_eq!(rows, world.state.leases.len());
            // Repeated at the same time, it changes nothing more.
            let state = world.state.clone();
            let again = world.ask(id, ask);
            prop_assert_eq!(&state, &world.state);
            if ask != LeaseAsk::Due {
                prop_assert_eq!(answer, again);
            }
        }
    }
}
