//! Messages for the running turn: one that joins it, and one that ends it and
//! takes the next turn.

use super::super::{queue, request};
use super::items::position;
use super::{Command, Item, New, Origin, Refusal, Turn};

type Done = Result<(), Refusal>;

impl Turn<'_> {
    pub(super) fn joins_the_turn(&mut self, command: Command) -> Done {
        match command {
            Command::HoldDelivery { operation } => self.hold_delivery(operation),
            Command::ReleaseDelivery {
                operation,
                by_person,
            } => self.release_delivery(&operation, by_person),
            Command::ReplaceTurn { new, by } => self.replace_turn(new, by),
            Command::Steer {
                id: Some(id),
                operation,
            } => self.steer_item(&id, operation),
            Command::Steer {
                id: None,
                operation,
            } => self.steer_new(&operation),
            Command::Steered {
                operation,
                delivered,
            } => self.steer_ended(&operation, delivered),
            _ => Ok(()),
        }
    }

    /// A message ID that names no other prompt of this session.
    fn unused(&self, cmid: &str) -> Done {
        if self.accepted(cmid) {
            return Err(Refusal::IdInUse);
        }
        Ok(())
    }

    /// A message of its own joins the turn. No row stands for it, so only its
    /// message ID is taken.
    fn steer_new(&self, operation: &str) -> Done {
        self.refuse_trashed()?;
        self.unused(operation)
    }

    /// An item joins the turn. It may do so under its own message ID.
    fn steer_item(&mut self, id: &str, operation: String) -> Done {
        let own = |items: &[Item]| {
            let at = position(items, id);
            at.is_some_and(|at| items[at].cmid.as_ref() == Some(&operation))
        };
        if !own(&self.s.queue) && !own(&self.s.drafts) {
            self.unused(&operation)?;
        }
        self.steer(id, operation)
    }

    /// Nothing else leaves until the message of `operation` did, or it is
    /// released.
    fn hold_delivery(&mut self, operation: String) -> Done {
        self.refuse_trashed()?;
        if self.s.identity.managed || self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        match &self.s.delivery_hold {
            Some(held) if *held == operation && self.s.unresolved.is_none() => return Ok(()),
            Some(_) => return Err(Refusal::Steered),
            None => self.unused(&operation)?,
        }
        self.s.delivery_hold = Some(operation);
        Ok(())
    }

    /// Only the operation that holds the queue releases it.
    fn release_delivery(&mut self, operation: &str, by_person: bool) -> Done {
        if (self.s.delivery_hold.as_deref()).is_some_and(|held| held != operation) {
            return Err(Refusal::NotCurrent);
        }
        if self.s.unresolved.is_some() && !by_person {
            return Err(Refusal::NotCurrent);
        }
        self.s.delivery_hold = None;
        if let Some(row) = self.s.unresolved.take().and_then(|of| of.row) {
            self.park(&row);
        }
        self.drain_automatic();
        Ok(())
    }

    /// The turn is over, and the message that ended it takes the next one, also
    /// through a pause. It is refused, and the hold stays, until the session
    /// has heard that the turn ended.
    fn replace_turn(&mut self, new: New, by: Origin) -> Done {
        let owns = self.s.delivery_hold.is_some() && self.s.delivery_hold == new.cmid;
        if !owns || self.s.unresolved.is_some() {
            return Err(Refusal::NotCurrent);
        }
        self.refuse_trashed()?;
        self.passes_pause(&by)?;
        let gate = self.s.gate(self.facts.unread);
        let context = || self.facts.context.allows(new.cmid.as_deref());
        if !queue::interrupts(gate, owns, context) {
            return Err(Refusal::NotIdle);
        }
        self.s.delivery_hold = None;
        let id = new.id.clone();
        self.submit_first(new, Some(by.clone()), by, true)?;
        // Without a way to the worker it is first in the queue, still asked for.
        if let Some(head) = self.s.queue.first_mut()
            && head.id == id
        {
            head.request = Some(request::Request { command: None });
        }
        // The message may have been taken before.
        self.drain_automatic();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::work::{NoticeSource, NoticeState};
    use super::super::super::{Now, Outcome, Rules, Status, stop};
    use super::super::{
        Command, Context, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal,
        Session, Stage, State, Text,
    };

    type Out = Outcome<State, Event, Effect>;

    fn give(state: &State, command: Command) -> Result<Out, Refusal> {
        let facts = Facts {
            open: true,
            unread: false,
            context: Context::Open,
            known: Vec::new(),
            prompts_held: false,
        };
        Session::decide(state, Input { facts, command }, Now::from_unix_ms(1_000))
    }

    fn idle() -> State {
        State::new(Identity::default(), Status::Running)
    }

    fn after(mut state: State, commands: impl IntoIterator<Item = Command>) -> State {
        for command in commands {
            state = give(&state, command).unwrap().state;
        }
        state
    }

    fn prompt(id: &str) -> Command {
        Command::Submit {
            new: New {
                id: id.into(),
                cmid: Some(id.into()),
                kind: Kind::Prompt,
                text: Text::Given,
            },
            origin: Some(Origin::Owner),
            by: Origin::Owner,
            front: false,
            managed: false,
        }
    }

    fn notice(id: &str) -> Command {
        Command::Tell {
            notice: id.into(),
            source: NoticeSource::BackgroundCommand,
            clear_generation: None,
            ends: None,
            reports: true,
            stored: None,
        }
    }

    const ARRIVED: Command = Command::Delivered {
        epoch: 1,
        from_seq: None,
    };
    const LOST: Command = Command::Unconfirmed { epoch: 1 };

    fn status(to: Status) -> Command {
        Command::StatusChanged {
            to,
            reason: stop::Reason::Other,
            by_restart: false,
        }
    }

    fn no_trace(epoch: u64, id: &str) -> Command {
        Command::NoTrace {
            epoch,
            absent: vec![id.into()],
            own: vec![id.into()],
        }
    }

    fn shown(id: &str) -> Command {
        Command::Shown {
            cmid: id.into(),
            origin: None,
        }
    }

    fn back(epoch: u64, passes: bool) -> Command {
        Command::Returned {
            epoch,
            keeps_request: true,
            passes,
            reason: None,
        }
    }

    fn sends(out: &Out) -> Vec<&str> {
        let mut ids = Vec::new();
        for effect in &out.effects {
            if let Effect::Send { id, .. } = effect {
                ids.push(id.as_str());
            }
        }
        ids
    }

    fn drops(out: &Out) -> Vec<&str> {
        let mut ids = Vec::new();
        for effect in &out.effects {
            if let Effect::Drop { id } = effect {
                ids.push(id.as_str());
            }
        }
        ids
    }

    fn drafts(state: &State) -> Vec<(&str, Kind)> {
        fn draft(item: &super::Item) -> (&str, Kind) {
            (item.id.as_str(), item.kind)
        }
        state.drafts.iter().map(draft).collect()
    }

    /// Whether its acceptance, its end or both are heard, and in which order, the text
    /// goes only when the agent has shown it, or stays as a draft.
    #[test]
    fn delivery_a2_accepted_exit_keeps_the_text_until_somebody_has_looked() {
        let ended = Command::TurnEnded {
            turn: None,
            normal: true,
        };
        let over = Command::Over { epoch: Some(1) };
        let busy = || status(Status::Busy);
        let ways = [
            (vec![ARRIVED, ended], true),
            (vec![ARRIVED, over.clone()], true),
            (vec![ARRIVED, Command::WorkerIdle { epoch: 1 }], true),
            (vec![over, ARRIVED], true),
            (vec![ARRIVED, busy(), status(Status::Running)], true),
            (vec![ARRIVED, busy(), status(Status::Crashed)], false),
            (vec![ARRIVED, status(Status::Exited)], false),
        ];
        for first in [notice("1"), prompt("1")] {
            for (way, runs) in &ways {
                let mut state = after(idle(), [first.clone(), prompt("2")]);
                for command in way {
                    let out = give(&state, command.clone()).unwrap();
                    assert_eq!((sends(&out), drops(&out)), (vec![], vec![]), "{way:?}");
                    state = out.state;
                }
                assert!(state.unshown() && state.flight.free(), "{way:?}");
                let next = if *runs { vec!["2"] } else { vec![] };

                let parked = give(&state, no_trace(1, "1")).unwrap();
                assert_eq!((sends(&parked), drops(&parked)), (next.clone(), vec![]));
                assert_eq!(drafts(&parked.state), [("1", Kind::Recovery)]);
                let late = give(&parked.state, shown("1")).unwrap();
                assert_eq!((sends(&late), drops(&late)), (vec![], vec!["1"]));

                let seen = give(&state, shown("1")).unwrap();
                assert_eq!((sends(&seen), drops(&seen)), (next, vec!["1"]));
                assert!(seen.state.drafts.is_empty());
            }
        }
    }

    #[test]
    fn delivery_a2_accepted_exit_says_of_a_notice_what_is_known() {
        let row = |out: &Out| {
            let row = |effect: &Effect| match effect {
                Effect::Notice { notice, row } if notice == "1" => Some(row.state),
                _ => None,
            };
            out.effects.iter().find_map(row)
        };
        let sent = after(idle(), [notice("1"), prompt("2"), ARRIVED]);
        let over = give(&sent, Command::Over { epoch: Some(1) }).unwrap();
        assert_eq!(row(&over), None, "it still counts as sent");
        let parked = give(&over.state, no_trace(1, "1")).unwrap();
        assert_eq!(row(&parked), Some(NoticeState::Unconfirmed));
        let ended = Some(NoticeState::Sent { turn_over: true });
        assert_eq!(row(&give(&over.state, shown("1")).unwrap()), ended);
        // Shown in the running turn, it ends with it, although the next one leaves.
        let runs = give(&sent, shown("1")).unwrap();
        assert_eq!((drops(&runs), row(&runs)), (vec!["1"], None));
        let over = give(&runs.state, Command::Over { epoch: Some(1) }).unwrap();
        assert_eq!((sends(&over), row(&over)), (vec!["2"], ended));
    }

    #[test]
    fn delivery_a2_progress_needs_evidence_and_then_sends_the_next_one_once() {
        let mut state = after(idle(), [prompt("1"), prompt("2"), LOST]);
        for command in [
            status(Status::Busy),
            Command::WorkerIdle { epoch: 1 },
            Command::WorkerIdle { epoch: 0 },
            status(Status::Running),
            no_trace(0, "1"),
            no_trace(1, "another"),
        ] {
            if let Ok(out) = give(&state, command) {
                assert_eq!((sends(&out), drops(&out)), (vec![], vec![]));
                state = out.state;
            }
        }
        assert!(state.unconfirmed());
        let parked = give(&state, no_trace(1, "1")).unwrap();
        assert_eq!(sends(&parked), ["2"]);
        assert_eq!(drafts(&parked.state), [("1", Kind::Recovery)]);
        let again = give(&parked.state, no_trace(1, "1")).unwrap_err();
        assert_eq!(again, Refusal::NotCurrent);
        let idle_again = give(&parked.state, Command::WorkerIdle { epoch: 1 });
        assert_eq!(idle_again.unwrap_err(), Refusal::NotCurrent);
    }

    #[test]
    fn delivery_a2_progress_respects_a_pause_a_hold_and_a_running_turn() {
        let pause = |on| Command::Pause { on };
        let hold = Command::HoldDelivery {
            operation: "op".into(),
        };
        for holds in [pause(true), hold, status(Status::Busy)] {
            let first = [prompt("1"), prompt("2"), LOST, holds.clone()];
            let parked = give(&after(idle(), first), no_trace(1, "1")).unwrap();
            assert_eq!(sends(&parked), [""; 0], "{holds:?}");
            assert_eq!(drafts(&parked.state), [("1", Kind::Recovery)]);
            if holds == pause(true) {
                let on = give(&parked.state, pause(false)).unwrap();
                assert_eq!(sends(&on), ["2"]);
            }
        }
    }

    /// Work that the worker began by itself has its own end.
    #[test]
    fn delivery_a2_progress_leaves_later_work_of_the_worker_alone() {
        let over = Command::Over { epoch: Some(1) };
        let own = Command::WorkerHoldsPrompt;
        let state = after(idle(), [prompt("1"), prompt("2"), ARRIVED, over, own]);
        let parked = give(&state, no_trace(1, "1")).unwrap();
        assert_eq!(sends(&parked), [""; 0]);
        let ended = give(&parked.state, Command::Over { epoch: None }).unwrap();
        assert_eq!(sends(&ended), ["2"]);
    }

    #[test]
    fn delivery_a2_proof_returns_one_attempt_once() {
        let state = after(idle(), [prompt("1"), prompt("2")]);
        let returned = give(&state, back(1, true)).unwrap().state;
        let queue: Vec<_> = returned.queue.iter().map(|item| &item.id).collect();
        assert_eq!(queue, ["1", "2"]);
        assert!(returned.returned_head().is_some_and(|back| back.passes));
        let twice = give(&returned, back(1, true)).unwrap_err();
        assert_eq!(twice, Refusal::NotCurrent);

        let retry = Command::Drain {
            by: super::super::super::queue::Drain::Retry,
            row: None,
            revive: false,
        };
        let newer = give(&returned, retry).unwrap();
        assert_eq!(sends(&newer), ["1"]);
        for stale in [back(1, true), LOST, ARRIVED, no_trace(1, "1")] {
            assert_eq!(give(&newer.state, stale), Err(Refusal::NotCurrent));
        }
        assert_eq!(newer.state.sent.unwrap().stage, Stage::Leaving);
    }

    /// The worker had accepted it and gives it back. Nobody showed it.
    #[test]
    fn delivery_a2_proof_returns_an_accepted_prompt_too() {
        let over = Command::Over { epoch: Some(1) };
        let retry = Command::Drain {
            by: super::super::super::queue::Drain::Retry,
            row: None,
            revive: false,
        };
        let empty = Command::Dropped {
            epoch: 1,
            retired: false,
        };
        for first in [notice("1"), prompt("1")] {
            for heard in [vec![ARRIVED], vec![ARRIVED, over.clone()]] {
                let state = after(idle(), [first.clone(), prompt("2")]);
                let state = after(state, heard);
                let out = give(&state, back(1, true)).unwrap();
                assert_eq!((sends(&out), drops(&out)), (vec![], vec![]));
                let queue: Vec<_> = out.state.queue.iter().map(|item| &item.id).collect();
                assert_eq!(queue, ["1", "2"]);
                assert!(out.state.sent.is_none() && out.state.flight.free());
                let next = give(&out.state, retry.clone()).unwrap();
                assert_eq!((sends(&next), drops(&next)), (vec!["1"], vec![]));

                // That it was empty contradicts that it arrived.
                let kept = give(&state, empty.clone()).unwrap();
                assert_eq!((sends(&kept), drops(&kept)), (vec!["2"], vec![]));
                assert_eq!(drafts(&kept.state), [("1", Kind::Recovery)]);
            }
        }
    }

    /// An echo while the attempt still leaves can be that of an earlier one. It counts
    /// also after the acceptance and a restart.
    #[test]
    fn delivery_a2_an_accepted_prompt_that_was_shown_before_is_never_sent_again() {
        for first in [notice("1"), prompt("1")] {
            let state = after(idle(), [first, prompt("2")]);
            let old = serde_json::to_value(&state).unwrap();
            assert!(old["sent"].get("shown").is_none());
            assert_eq!(serde_json::from_value::<State>(old).unwrap(), state);
            let state = after(state, [shown("1"), ARRIVED]);
            let stored = serde_json::to_string(&state).unwrap();
            let state: State = serde_json::from_str(&stored).unwrap();
            assert!(state.sent.as_ref().unwrap().shown);
            let out = give(&state, back(1, true)).unwrap();
            assert_eq!((sends(&out), drops(&out)), (vec!["2"], vec!["1"]));
            assert!(out.state.queue.is_empty() && out.state.drafts.is_empty());
        }
    }

    /// It came back and waits to leave again when the agent shows it after all. It can
    /// have left under the ID of the attempt.
    #[test]
    fn delivery_a2_proof_gives_way_to_an_echo() {
        for (first, dropped) in [(notice("1"), true), (prompt("1"), false)] {
            for (passes, named) in [(true, true), (false, true), (true, false)] {
                let commands = [first.clone(), prompt("2"), back(1, passes)];
                let mut state = after(idle(), commands);
                if !named && !dropped {
                    state.queue[0].cmid = None;
                }
                let out = give(&state, shown("1")).unwrap();
                assert_eq!(sends(&out), ["2"]);
                assert!(out.state.came_back.is_none() && out.state.queue.is_empty());
                // A person may have changed the prompt, so it stays as a draft.
                let kept = [("1", Kind::Recovery)];
                assert_eq!(drops(&out) == ["1"], dropped);
                assert_eq!(drafts(&out.state) == kept, !dropped);
                // Told again, it still loses nothing.
                assert_eq!(drops(&give(&out.state, shown("1")).unwrap()), [""; 0]);
            }
        }
    }

    /// Whoever holds the item lets go of it, and it still does not leave again.
    #[test]
    fn delivery_a2_proof_gives_way_to_an_echo_although_somebody_holds_it() {
        let edit = |id: Option<&str>| Command::Edit {
            id: id.map(Into::into),
            token: None,
        };
        let steer = Command::Steer {
            id: Some("1".into()),
            operation: "op".into(),
        };
        let steered = |delivered| Command::Steered {
            operation: "op".into(),
            delivered,
        };
        let holds = [
            (edit(Some("1")), edit(None), true),
            (steer.clone(), steered(false), true),
            (steer, steered(true), false),
        ];
        for first in [notice("1"), prompt("1")] {
            for (hold, ends, kept) in &holds {
                let start = [first.clone(), prompt("2"), back(1, true), hold.clone()];
                let mut state = after(idle(), start);
                let mut sent = Vec::new();
                for command in [shown("1"), ends.clone()] {
                    let out = give(&state, command).unwrap();
                    sent.extend(sends(&out).into_iter().map(str::to_owned));
                    state =
                        serde_json::from_str(&serde_json::to_string(&out.state).unwrap()).unwrap();
                }
                assert_eq!(sent, ["2"], "{hold:?} {ends:?}");
                assert_eq!(drafts(&state) == [("1", Kind::Recovery)], *kept);
            }
        }
    }

    /// The echo of an earlier attempt comes while the next one is about to leave. That
    /// one asks for its stage first, does not leave, and says so.
    #[test]
    fn delivery_a2_an_echo_stops_the_attempt_that_has_not_left() {
        let retry = Command::Drain {
            by: super::super::super::queue::Drain::Retry,
            row: None,
            revive: false,
        };
        let dropped = Command::Dropped {
            epoch: 2,
            retired: false,
        };
        for first in [notice("1"), prompt("1")] {
            let ways = [
                (dropped.clone(), 1),
                (back(2, true), 1),
                (dropped.clone(), 2),
                (back(2, true), 2),
            ];
            for (ends, echoes) in ways {
                let start = [first.clone(), prompt("2"), back(1, true), retry.clone()];
                let state = after(idle(), start);
                assert_eq!(state.sent.as_ref().unwrap().stage, Stage::Leaving);
                let state = after(state, [shown("1")]);
                assert_eq!(state.sent.as_ref().unwrap().stage, Stage::Delivered);
                let (state, gone) = if echoes == 2 {
                    let out = give(&state, shown("1")).unwrap();
                    assert_eq!((sends(&out), drops(&out)), (vec![], vec!["1"]));
                    (out.state, vec![])
                } else {
                    (state, vec!["1"])
                };
                let out = give(&state, ends).unwrap();
                assert_eq!((sends(&out), drops(&out)), (vec!["2"], gone));
                assert!(out.state.drafts.is_empty() && out.state.queue.is_empty());
                assert!(!out.events.contains(&Event::Cancelled { cmid: "1".into() }));
                let row = |effect: &Effect| match effect {
                    Effect::Notice { row, .. } => Some(row.state),
                    _ => None,
                };
                let told = (first == notice("1")).then_some(NoticeState::Sent { turn_over: true });
                assert_eq!(out.effects.iter().find_map(row), told);
            }
        }
    }

    /// With nothing to say it goes, and with a used-up message ID a person decides.
    #[test]
    fn delivery_a2_retired_keeps_the_text_once_and_sends_nothing() {
        let dropped = |epoch, retired| Command::Dropped { epoch, retired };
        for first in [notice("1"), prompt("1")] {
            let state = after(idle(), [first, prompt("2")]);
            let empty = give(&state, dropped(1, false)).unwrap();
            assert_eq!((drops(&empty), drafts(&empty.state)), (vec!["1"], vec![]));

            let kept = give(&state, dropped(1, true)).unwrap();
            assert_eq!((sends(&kept), drops(&kept)), (vec!["2"], vec![]));
            assert_eq!(drafts(&kept.state), [("1", Kind::Recovery)]);
            assert_eq!(kept.state.drafts[0].schedule, None);
            // Told again, also after a restart. An echo is that of another prompt.
            let stored = serde_json::to_string(&kept.state).unwrap();
            let state: State = serde_json::from_str(&stored).unwrap();
            for retired in [true, false] {
                let again = give(&state, dropped(1, retired));
                assert_eq!(again.unwrap_err(), Refusal::NotCurrent);
            }
            assert_eq!(drops(&give(&state, shown("1")).unwrap()), [""; 0]);
            let same_id = Command::SendDraft {
                id: "1".into(),
                cmid: None,
                front: false,
                by: Origin::Owner,
            };
            assert_eq!(give(&state, same_id), Err(Refusal::IdInUse));
        }
    }

    #[test]
    fn delivery_a2_retired_keeps_a_cancelled_one_but_none_of_the_superagent() {
        let cancel = Command::CancelQueued { cmid: "1".into() };
        let retired = Command::Dropped {
            epoch: 1,
            retired: true,
        };
        let state = after(idle(), [prompt("1"), cancel]);
        let kept = give(&state, retired.clone()).unwrap();
        let uncertain = Event::CancelUncertain { cmid: "1".into() };
        assert!(kept.events.contains(&uncertain));
        assert_eq!(drafts(&kept.state), [("1", Kind::Recovery)]);

        let supervise = Command::Supervise {
            new: New {
                id: "1".into(),
                cmid: Some("1".into()),
                kind: Kind::Supervised,
                text: Text::Given,
            },
            by: Origin::controller("superagent"),
            pair: true,
        };
        let out = give(&after(idle(), [supervise]), retired).unwrap();
        assert_eq!((drops(&out), drafts(&out.state)), (vec!["1"], vec![]));
    }

    #[test]
    fn delivery_a2_a_flag_that_is_not_set_is_not_written() {
        let old = serde_json::json!({"type": "dropped", "epoch": 1});
        let command: Command = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(command).unwrap(), old);
    }

    /// However early or often the echo is told, the next prompt leaves with the end of
    /// the turn.
    #[test]
    fn delivery_a2_an_echo_before_the_end_delays_nothing() {
        let over = || Command::Over { epoch: Some(1) };
        let ways = [
            vec![shown("1"), ARRIVED, shown("1"), over()],
            vec![ARRIVED, shown("1"), shown("1"), over()],
            vec![ARRIVED, over(), shown("1"), shown("1")],
            vec![over(), LOST, shown("1")],
            vec![LOST, shown("1"), over()],
        ];
        for way in ways {
            let mut state = after(idle(), [prompt("1"), prompt("2")]);
            let (mut sent, mut dropped) = (0, 0);
            for command in &way {
                if let Ok(out) = give(&state, command.clone()) {
                    sent += sends(&out).len();
                    dropped += drops(&out).len();
                    state = out.state;
                }
            }
            assert_eq!((sent, dropped), (1, 1), "{way:?}");
            assert_eq!(state.sent.unwrap().item.id, "2", "{way:?}");
        }
    }

    #[test]
    fn delivery_a2_an_echo_counts_for_its_own_prompt_only() {
        let over = Command::Over { epoch: Some(1) };
        let state = after(idle(), [prompt("1"), prompt("2"), ARRIVED, over.clone()]);
        let of = |cmid: &str, origin| Command::Shown {
            cmid: cmid.into(),
            origin: Some(origin),
        };
        let other = give(&state, of("1", Origin::Automation));
        // The item has the same ID here, which names it whatever the origin is.
        assert_eq!(sends(&other.unwrap()), ["2"]);

        let mut named = state;
        named.sent.as_mut().unwrap().item.cmid = Some("m".into());
        let foreign = give(&named, of("m", Origin::Automation)).unwrap();
        assert_eq!((sends(&foreign), &foreign.state), (vec![], &named));
        assert_eq!(sends(&give(&named, of("m", Origin::Owner)).unwrap()), ["2"]);
        // It left under the ID of the attempt.
        named.sent.as_mut().unwrap().item.cmid = None;
        assert_eq!(sends(&give(&named, shown("1")).unwrap()), ["2"]);
    }

    /// What holds the queue still does when it becomes known what happened, and the
    /// state survives a restart.
    #[test]
    fn delivery_a2_what_holds_an_unshown_session_still_holds_it() {
        let hold = Command::HoldDelivery {
            operation: "op".into(),
        };
        let stop = Command::AskStop { by: Origin::Owner };
        let over = || Command::Over { epoch: Some(1) };
        let holds = [
            vec![over(), Command::Pause { on: true }],
            vec![over(), hold],
            vec![status(Status::Busy), stop, status(Status::Interrupted)],
        ];
        for how in holds {
            let mut state = after(idle(), [prompt("1"), prompt("2"), ARRIVED]);
            state = after(state, how.clone());
            assert!(state.unshown());
            let stored = serde_json::to_string(&state).unwrap();
            assert_eq!(serde_json::from_str::<State>(&stored).unwrap(), state);
            for known in [shown("1"), no_trace(1, "1")] {
                let out = give(&state, known).unwrap();
                assert_eq!(sends(&out), [""; 0], "{how:?}");
                assert_eq!(out.state.queue.len(), 1);
            }
        }
    }
}
