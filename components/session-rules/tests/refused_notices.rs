//! When a notice that was refused for good leaves, and who passes it. One table over
//! every cause and every kind of head.

use matrix_session_rules::queue::Drain;
use matrix_session_rules::session::{
    Command, Context, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal, Session,
    State, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, stop};

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn decide(state: &State, prompts_held: bool, command: Command) -> Decided {
    let facts = Facts {
        open: true,
        unread: false,
        context: Context::Open,
        known: Vec::new(),
        prompts_held,
    };
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(1_000))
}

/// What leaves with this command. A refused command changes nothing.
fn step(state: &mut State, held: bool, command: Command) -> Option<String> {
    let out = decide(state, held, command).ok()?;
    *state = out.state;
    out.effects.into_iter().find_map(|effect| match effect {
        Effect::Send { id, .. } => Some(id),
        _ => None,
    })
}

fn submit(id: &str, kind: Kind, by: Origin) -> Command {
    Command::Submit {
        new: New {
            id: id.to_owned(),
            cmid: Some(format!("c-{id}")),
            kind,
            text: Text::Given,
        },
        origin: Some(by.clone()),
        by,
        front: false,
        managed: false,
    }
}

fn mine(id: &str) -> Command {
    submit(id, Kind::Prompt, Origin::Owner)
}

fn status(to: Status, reason: stop::Reason) -> Command {
    Command::StatusChanged {
        to,
        reason,
        by_restart: false,
    }
}

fn drain(by: Drain) -> Command {
    Command::Drain {
        by,
        row: Some("n".to_owned()),
        revive: true,
    }
}

fn queue(state: &State) -> Vec<&str> {
    state.queue.iter().map(|item| item.id.as_str()).collect()
}

fn idle(claude: bool) -> State {
    let identity = Identity {
        counts_restarts: claude,
        ..Identity::default()
    };
    State::new(identity, Status::Running)
}

/// How the head came to be there.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Fresh,
    /// It came back for a reason that passes.
    Waits,
    Refused,
}

/// An idle session with `n` first.
fn with(row: Row, kind: Kind, claude: bool) -> State {
    let mut state = idle(claude);
    let by = Origin::controller("notices");
    if row == Row::Fresh {
        step(&mut state, false, Command::Pause { on: true });
        assert_eq!(step(&mut state, false, submit("n", kind, by)), None);
        state.paused = false;
        return state;
    }
    let left = step(&mut state, false, submit("n", kind, by));
    assert_eq!(left.as_deref(), Some("n"));
    let back = Command::Returned {
        epoch: state.sent.as_ref().unwrap().epoch,
        keeps_request: false,
        passes: row == Row::Waits,
        reason: None,
    };
    assert_eq!(step(&mut state, false, back), None);
    assert_eq!(queue(&state), ["n"]);
    state
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cause {
    SlowRetry,
    /// Its Machine is back.
    MachineBack,
    /// The worker crashed and runs again.
    WorkerBack,
    OwnerAsks,
    ProgramAsks,
    NobodyAsks,
    RepeatedRequest,
    WaitOver,
    /// Also a command of maintenance that was decided before the refusal.
    Automatic,
    QueueChanges,
    TurnEnds,
    StatusRepeats,
    Stops,
    StopRepeats,
}

const CAUSES: [Cause; 14] = [
    Cause::SlowRetry,
    Cause::MachineBack,
    Cause::WorkerBack,
    Cause::OwnerAsks,
    Cause::ProgramAsks,
    Cause::NobodyAsks,
    Cause::RepeatedRequest,
    Cause::WaitOver,
    Cause::Automatic,
    Cause::QueueChanges,
    Cause::TurnEnds,
    Cause::StatusRepeats,
    Cause::Stops,
    Cause::StopRepeats,
];

impl Cause {
    /// What leaves. The last command is the cause.
    fn comes(self, state: &mut State) -> Option<String> {
        let asks = |by| Command::SendNow {
            id: "n".to_owned(),
            by,
            command: None,
        };
        let hibernated = || status(Status::Exited, stop::Reason::Hibernated);
        let last = match self {
            Self::SlowRetry => drain(Drain::SlowRetry),
            Self::MachineBack => drain(Drain::WorkerBack),
            Self::WorkerBack => {
                let crashed = status(Status::Crashed, stop::Reason::Other);
                assert_eq!(step(state, false, crashed), None);
                status(Status::Running, stop::Reason::Other)
            }
            Self::OwnerAsks => asks(Origin::Owner),
            Self::ProgramAsks => asks(Origin::Automation),
            Self::NobodyAsks => drain(Drain::Requested),
            Self::RepeatedRequest => drain(Drain::RepeatedRequest),
            Self::WaitOver => drain(Drain::Retry),
            Self::Automatic => drain(Drain::Automatic),
            Self::QueueChanges => {
                let on = Command::Pause { on: true };
                assert_eq!(step(state, false, on), None);
                Command::Pause { on: false }
            }
            Self::TurnEnds => {
                // The turn of the worker's own: nothing of the queue left for it.
                let busy = status(Status::Busy, stop::Reason::Other);
                state.status = Status::Running;
                state.paused = true;
                assert_eq!(step(state, false, busy), None);
                state.paused = false;
                status(Status::Running, stop::Reason::Other)
            }
            Self::StatusRepeats => status(Status::Running, stop::Reason::Other),
            Self::Stops => hibernated(),
            Self::StopRepeats => {
                state.paused = true;
                assert_eq!(step(state, false, hibernated()), None);
                state.paused = false;
                hibernated()
            }
        };
        step(state, false, last)
    }

    /// The only causes for which a refused notice leaves.
    fn lets_a_refused_notice_go(self) -> bool {
        matches!(
            self,
            Self::SlowRetry | Self::MachineBack | Self::WorkerBack | Self::OwnerAsks
        )
    }

    /// The cause that lets this one go whatever happened to it before.
    fn lets_go(self, refused: bool) -> bool {
        match self {
            // There is no request that could be repeated.
            Self::RepeatedRequest => false,
            Self::WaitOver => !refused,
            _ => true,
        }
    }
}

#[test]
fn a_refused_notice_leaves_only_for_these_causes() {
    let mut wrong = Vec::new();
    for claude in [false, true] {
        for kind in [Kind::Notice, Kind::Prompt] {
            for row in [Row::Fresh, Row::Waits, Row::Refused] {
                for cause in CAUSES {
                    let mut state = with(row, kind, claude);
                    let left = cause.comes(&mut state).is_some();
                    let refused = row == Row::Refused;
                    let expected = if refused && kind == Kind::Notice && !claude {
                        cause.lets_a_refused_notice_go()
                    } else {
                        cause.lets_go(refused)
                    };
                    if left != expected {
                        wrong.push((claude, kind, row, cause, left));
                    }
                    // What stays is still what it was.
                    if !left {
                        assert_eq!(queue(&state), ["n"]);
                        let back = state.returned_head();
                        assert_eq!(
                            back.map(|back| back.passes),
                            match row {
                                Row::Fresh => None,
                                Row::Waits => Some(true),
                                Row::Refused => Some(false),
                            }
                        );
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_program_that_asks_for_a_refused_notice_changes_nothing() {
    let mut state = with(Row::Refused, Kind::Notice, false);
    let other = submit("a", Kind::Prompt, Origin::Automation);
    assert_eq!(step(&mut state, false, other), None);
    let asks = |id: &str| Command::SendNow {
        id: id.to_owned(),
        by: Origin::Automation,
        command: Some("asked".to_owned()),
    };
    let refused = decide(&state, false, asks("n")).unwrap_err();
    assert_eq!(refused, Refusal::PromptsHeld);
    assert_eq!(step(&mut state, false, asks("a")).as_deref(), Some("a"));
}

/// The end of the turn of the prompt that is on its way.
fn over(state: &mut State, held: bool) -> Option<String> {
    let sent = state.sent.as_ref().unwrap();
    let (epoch, from_seq) = (sent.epoch, None);
    let (cmid, origin) = (sent.item.id.clone(), None);
    let arrived = Command::Delivered { epoch, from_seq };
    assert_eq!(step(state, held, arrived), None);
    assert_eq!(step(state, held, Command::Shown { cmid, origin }), None);
    step(state, held, Command::Over { epoch: Some(epoch) })
}

#[test]
fn a_prompt_of_a_person_always_passes_a_refused_notice() {
    for held in [false, true] {
        let mut state = with(Row::Refused, Kind::Notice, false);
        let automatic = submit("a", Kind::Prompt, Origin::Automation);
        assert_eq!(step(&mut state, held, automatic), None);
        // At once, and from the queue at the end of the turn.
        assert_eq!(step(&mut state, held, mine("p")).as_deref(), Some("p"));
        for id in ["q", "r"] {
            assert_eq!(step(&mut state, held, mine(id)), None);
        }
        assert_eq!(queue(&state), ["n", "a", "q", "r"], "the order stays");
        assert_eq!(over(&mut state, held).as_deref(), Some("q"));
        // The hold ends meanwhile.
        assert_eq!(over(&mut state, false).as_deref(), Some("r"));
        assert_eq!(over(&mut state, false), None);
        assert_eq!(queue(&state), ["n", "a"]);
        assert!(!state.returned_head().unwrap().passes);
        // The automatic one had its place behind the notice, and goes after it.
        let slow = drain(Drain::SlowRetry);
        assert_eq!(step(&mut state, false, slow).as_deref(), Some("n"));
        assert_eq!(over(&mut state, false).as_deref(), Some("a"));
    }
}

/// Nobody passes one that has not been refused, nor one to Claude, as before.
#[test]
fn nobody_passes_another_notice() {
    let others = [
        (Row::Fresh, false),
        (Row::Waits, false),
        (Row::Fresh, true),
        (Row::Waits, true),
        (Row::Refused, true),
    ];
    for (row, claude) in others {
        let mut state = with(row, Kind::Notice, claude);
        assert_eq!(step(&mut state, false, mine("p")), None, "{row:?}");
        assert_eq!(queue(&state), ["n", "p"]);
        let repeated = status(Status::Running, stop::Reason::Other);
        assert_eq!(step(&mut state, false, repeated).as_deref(), Some("n"));
    }
}

/// The owner asks for the notice itself while a prompt of theirs waits as well.
#[test]
fn an_owner_who_asks_for_the_notice_gets_the_notice() {
    let mut state = with(Row::Refused, Kind::Notice, false);
    for command in [Command::Pause { on: true }, mine("p")] {
        assert_eq!(step(&mut state, false, command), None);
    }
    let asks = Command::SendNow {
        id: "n".to_owned(),
        by: Origin::Owner,
        command: None,
    };
    assert_eq!(step(&mut state, false, asks).as_deref(), Some("n"));
    assert_eq!(queue(&state), ["p"]);
}
