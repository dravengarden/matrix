//! A new agent gets the same rows from the session of an actor as from one of the Hub.
use super::*;
use crate::core::session_continuation::{AdmittedQueuedConsume, PendingTransferBegin};

const TO: &str = "t";
const CHANGE: &str = "change/op/t";

fn decide(state: &mut actor::State, command: Command) -> Result<(), actor::Refusal> {
    let facts = actor::Facts {
        open: true,
        unread: false,
        context: actor::Context::Open,
        known: Vec::new(),
        prompts_held: false,
    };
    let input = actor::Input { facts, command };
    let out = actor::Session::decide(state, input, rule_now())?;
    assert!(
        !out.effects
            .iter()
            .any(|it| matches!(it, Effect::Send { .. }))
    );
    *state = out.state;
    Ok(())
}

impl Pair {
    /// The rows of a session of the Hub.
    fn rows(&self, session: &str) -> [Vec<Row>; 2] {
        let sessions = self.hub.inner.sessions.lock();
        let s = &sessions[session];
        [&s.queue, &s.drafts].map(|rows| rows.iter().map(hub_row).collect())
    }

    fn items(&self, state: &actor::State) -> [Vec<Row>; 2] {
        let row = |item| item_row(item, &self.texts);
        [&state.queue, &state.drafts].map(|items| items.iter().map(row).collect())
    }

    /// How many rows moved. None if the actor's session cannot go now.
    fn changes(&mut self, dice: &mut Dice) -> Option<usize> {
        let change = CHANGE.to_owned();
        let back = None;
        decide(&mut self.state, Command::HandOver { change, back }).ok()?;
        let hub = self.hub.clone();
        let status = hub.session_info(S).unwrap().meta.status;
        assert!(!hub.session_has_in_flight_prompt(S), "{status:?}");
        assert!(!matches!(status, Status::Busy | Status::Starting));
        hub.create_local_session(
            TO.to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "t".to_owned(),
            SessionOrigin::Web,
            false,
        );
        // Nothing leaves there, so both have all rows.
        hub.set_paused(TO, true);
        let mut new = actor::State::new(actor::Identity::default(), RuleStatus::Running);
        new.paused = true;

        let (caller, by) = Self::caller(dice);
        let prompts = self.state.queue.iter();
        let prompts = prompts.filter(|item| matches!(item.kind, actor::Kind::Prompt));
        let prompts: Vec<_> = prompts.map(|item| item.id.clone()).collect();
        let made_of = dice.pick(&prompts).filter(|_| dice.roll(2) == 0);
        let same_text = dice.roll(3) > 0;
        let consumed = made_of.as_ref();
        let consume = consumed.map(|id| AdmittedQueuedConsume {
            id: self.hub_id(id),
            text: match same_text {
                true => self.texts[id].clone(),
                false => "before somebody edited it".to_owned(),
            },
            content: Vec::new(),
        });
        let consumed = consumed.map(|id| actor::Consumed { id, same_text });

        let load = self.state.load(CHANGE, &by, false, consumed);
        let moved = load.queue.len() + load.drafts.len();
        let command = Command::TakeOver {
            change: CHANGE.to_owned(),
            load: Box::new(load),
            known: None,
        };
        decide(&mut new, command).unwrap();
        let change = CHANGE.to_owned();
        let moved_all = Command::HandedOver {
            change,
            moved: true,
        };
        decide(&mut self.state, moved_all).unwrap();

        match hub.begin_transfer_pending_on_replace(S, TO, consume.as_ref(), &caller) {
            PendingTransferBegin::Prepared(plan) => {
                hub.commit_transfer_pending_memory(*plan);
            }
            PendingTransferBegin::NoChanges => assert_eq!(moved, 0),
            _ => panic!("the Hub moves nothing"),
        }
        assert_eq!(self.rows(TO), self.items(&new), "the new session");
        assert_eq!(self.rows(S), self.items(&self.state), "the original");
        Some(moved)
    }
}

#[test]
fn a_new_agent_gets_random_rows_as_in_the_hub() {
    let (mut held, mut moved) = (0, 0);
    let mut differ = Vec::new();
    for seed in 1..=RUNS {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut pair = Pair::new(["codex", "claude-code"][dice.roll(2)]);
        for _ in 0..dice.roll(STEPS) {
            pair.step(&mut dice);
        }
        let done = std::panic::AssertUnwindSafe(|| pair.changes(&mut dice));
        match std::panic::catch_unwind(done) {
            Ok(None) => {}
            Ok(Some(rows)) => (held, moved) = (held + 1, moved + rows),
            Err(_) => differ.push(seed),
        }
    }
    assert!(differ.is_empty(), "these seeds differ: {differ:?}");
    assert!(
        held > RUNS / 20 && moved > 200,
        "{held} changes, {moved} rows"
    );
}
