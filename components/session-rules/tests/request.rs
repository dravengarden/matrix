//! A request that had to wait is sent once, however often it is repeated.

use matrix_session_rules::request::*;
use matrix_session_rules::{Now, Rules, Status, settled};
use proptest::prelude::*;
use serde_json::{Value, json};

const HOUR: i64 = 60 * 60 * 1000;

const fn at(ms: i64) -> Now {
    Now::from_unix_ms(ms)
}

/// The bookkeeping with the receipts its effects write.
#[derive(Default)]
struct Session {
    state: State,
    receipts: Receipts,
}

impl Session {
    fn apply(&mut self, command: Command, now: Now) -> Option<Request> {
        let outcome = settled(Requests::decide(&self.state, command, now));
        self.state = outcome.state;
        for effect in outcome.effects {
            match effect {
                Effect::End { command } => self.receipts.end(command, now),
                Effect::Reopen { command } => self.receipts.reopen(&command),
            }
        }
        let restored = |event| match event {
            Event::Restored { request } => request,
        };
        outcome.events.into_iter().map(restored).next()
    }

    fn queue(&mut self, displaced: &[&str], head: Option<&str>) {
        let command = Command::QueueChanged {
            displaced: displaced.iter().map(|&command| command.into()).collect(),
            head: head.map(str::to_owned),
        };
        self.apply(command, at(0));
    }

    fn leave(&mut self, cmid: &str, command: Option<&str>) {
        let command = Command::Dispatched {
            cmid: cmid.into(),
            command: command.map(str::to_owned),
        };
        self.apply(command, at(0));
    }

    fn come_back(&mut self, cmid: &str, first: bool, requested: bool) -> Option<Request> {
        let command = Command::Returned {
            cmid: Some(cmid.into()),
            first,
            requested,
            occupied: false,
        };
        self.apply(command, at(0))
    }

    fn knows(&self, command: &str) -> bool {
        self.receipts.knows(command, at(0))
    }
}

#[test]
fn a_request_ends_when_it_is_displaced_or_its_row_is_gone() {
    let mut session = Session::default();
    session.queue(&[], Some("a"));
    session.queue(&[], Some("a"));
    assert!(!session.knows("a"));
    session.queue(&["a"], Some("b"));
    assert!(session.knows("a") && !session.knows("b"));
    session.queue(&[], None);
    assert!(session.knows("b"));
}

#[test]
fn a_returned_request_waits_again_under_the_same_command() {
    let mut session = Session::default();
    session.queue(&[], Some("send"));
    session.leave("prompt", Some("send"));
    assert!(session.state.receipt_last);
    session.queue(&[], None);
    assert!(
        session.knows("send"),
        "a repeat while it is out sends nothing"
    );
    assert_eq!(
        session.come_back("other", true, true),
        Some(Request::default())
    );
    let request = session.come_back("prompt", true, true).unwrap();
    assert_eq!(request.command.as_deref(), Some("send"));
    assert!(!session.knows("send"));
    assert_eq!(
        session.come_back("prompt", true, true),
        Some(Request::default()),
        "the command returns once"
    );
}

#[test]
fn a_request_that_does_not_return_to_the_head_has_ended() {
    for (first, requested) in [(false, true), (true, false)] {
        let mut session = Session::default();
        session.leave("prompt", Some("send"));
        assert_eq!(session.come_back("prompt", first, requested), None);
        assert!(session.knows("send"));
    }
}

#[test]
fn receipts_outlive_every_repeat_and_then_make_room() {
    let mut receipts = Receipts::default();
    receipts.end("a".into(), at(0));
    assert!(receipts.knows("a", at(REPLAY_HORIZON_MS + CLOCK_SKEW_MS)));
    assert!(!receipts.knows("a", at(REPLAY_HORIZON_MS + CLOCK_SKEW_MS + 1)));
    for n in 1..MAX_RECEIPTS {
        receipts.end(n.to_string(), at(0));
    }
    assert!(!receipts.admit(at(HOUR)));
    assert!(receipts.admit(at(26 * HOUR)));
}

#[test]
fn the_ledger_is_written_only_when_it_changed() {
    let stored = json!([{"cmid": "a", "at_ms": 5}, "old", "x".repeat(200), {"cmid": 1}]);
    let mut receipts = Receipts::restored(Some(&stored), at(7));
    assert_eq!(receipts.take_unwritten(), None);
    assert!(receipts.knows("a", at(7)) && receipts.knows("old", at(7)));
    receipts.reopen("a");
    let expected = json!([{"cmid": "old", "at_ms": 7}]);
    assert_eq!(receipts.take_unwritten(), Some(expected));
    assert_eq!(receipts.take_unwritten(), None);
}

fn row(id: &str, command: Option<&str>) -> Row {
    Row {
        id: id.into(),
        request: command.map(|command| Request {
            command: Some(command.into()),
        }),
    }
}

#[test]
fn a_restart_does_not_revive_a_request_that_ended() {
    let mut receipts = Receipts::default();
    receipts.end("done".into(), at(0));
    let mut rows = [row("q1", Some("done")), row("q2", Some("behind"))];
    let (state, corrected) = restore(&mut receipts, None, &mut rows, at(1));
    assert!(corrected && rows.iter().all(|row| row.request.is_none()));
    assert!(receipts.knows("behind", at(1)));
    assert_eq!(state, State::default());
    let again = restore(&mut receipts, None, &mut rows, at(2));
    assert_eq!(again, (State::default(), false));
}

#[test]
fn an_older_wait_gives_its_request_to_the_row_it_names() {
    let wait = |row: &str| json!({"explicit": true, "row": row, "cmid": "send"});
    let mut receipts = Receipts::default();
    let mut rows = [row("q1", None)];
    let (state, corrected) = restore(&mut receipts, Some(&wait("q1")), &mut rows, at(0));
    assert!(corrected);
    assert_eq!(state.held.as_deref(), Some("send"));
    let (_, corrected) = restore(&mut receipts, Some(&wait("q1")), &mut rows, at(0));
    assert!(!corrected, "it moved once");

    let mut rows = [row("q2", None)];
    let (_, corrected) = restore(&mut receipts, Some(&wait("q1")), &mut rows, at(0));
    assert!(!corrected && rows[0].request.is_none());
    assert!(
        receipts.knows("send", at(0)),
        "another row does not inherit it"
    );
}

#[test]
fn a_wait_keeps_its_start_and_the_machine_retry() {
    let first = next_wait(None, TARGET_REASON, at(5));
    assert!(awaits_target(&first));
    let mut second = next_wait(Some(&first), "memory", at(9));
    assert_eq!(second["since_ms"], 5);
    assert!(awaits_target(&second));
    second["retry_dispatch"] = json!("p");
    second["row"] = json!("q1");
    let third = next_wait(Some(&second), "slots", at(10));
    assert_eq!(third["retry_dispatch"], "p");
    assert_eq!(without_legacy(second)["row"], Value::Null);
    assert!(!awaits_target(&next_wait(None, "memory", at(1))));
}

#[test]
fn an_abandoned_wait_retires_and_a_live_one_does_not() {
    let wait = json!({"retry_dispatch": "p"});
    let head = |cmid, requested| Some(Head { cmid, requested });
    let ended = |status, head| retires(Some(&wait), status, false, false, head);
    let (crashed, running) = (Status::Crashed, Status::Running);
    assert!(ended(running, None));
    assert!(!ended(running, head(Some("x"), false)));
    assert!(ended(crashed, head(Some("x"), false)));
    assert!(!ended(crashed, head(Some("p"), false)), "it came back");
    let interrupted = Status::Interrupted;
    assert!(!ended(interrupted, head(Some("p"), false)), "it is shown");
    assert!(ended(interrupted, head(Some("x"), false)));
    assert!(!ended(crashed, head(Some("x"), true)));
    assert!(!retires(None, crashed, true, false, None), "a turn runs");
    assert!(!retires(None, crashed, false, true, head(None, false)));
}

#[test]
fn only_a_returned_head_goes_again_after_a_crash_or_a_restart() {
    let unnamed = json!({});
    let named = json!({"retry_dispatch": "p"});
    let head = |cmid| Head {
        cmid,
        requested: false,
    };
    let goes = |wait, status, cut_off, cmid| returned_dispatch(wait, status, cut_off, head(cmid));
    let (crashed, interrupted) = (Status::Crashed, Status::Interrupted);
    assert!(goes(Some(&named), crashed, false, Some("p")));
    assert!(goes(Some(&named), interrupted, true, Some("p")));
    assert!(
        !goes(Some(&named), interrupted, false, Some("p")),
        "stopped"
    );
    for status in [crashed, interrupted] {
        assert!(!goes(Some(&named), status, true, Some("x")), "another head");
        assert!(!goes(Some(&named), status, true, None));
        assert!(!goes(Some(&unnamed), status, true, Some("p")), "not named");
        assert!(!goes(Some(&unnamed), status, true, None));
        assert!(!goes(None, status, true, Some("p")));
    }
    for status in [
        Status::Running,
        Status::Busy,
        Status::Exited,
        Status::Starting,
    ] {
        assert!(!goes(Some(&named), status, true, Some("p")));
    }
}

#[derive(Debug, Clone)]
enum Step {
    Hold(u8),
    Remove,
    Send,
    Return(bool),
}

proptest! {
    /// At any time a command that was taken is exactly one of: held by the
    /// head, or remembered as ended. A repeat therefore never sends anew.
    #[test]
    fn a_taken_command_waits_or_has_a_receipt(
        steps in proptest::collection::vec(
            prop_oneof![
                (0..200_u8).prop_map(Step::Hold),
                Just(Step::Remove),
                Just(Step::Send),
                any::<bool>().prop_map(Step::Return),
            ],
            0..50,
        )
    ) {
        let mut session = Session::default();
        let mut head: Option<String> = None;
        let mut taken: Vec<String> = Vec::new();
        for step in steps {
            match step {
                Step::Hold(n) => {
                    let command = n.to_string();
                    if taken.contains(&command) {
                        continue;
                    }
                    taken.push(command.clone());
                    let displaced: Vec<_> = head.replace(command).into_iter().collect();
                    let displaced: Vec<_> = displaced.iter().map(String::as_str).collect();
                    session.queue(&displaced, head.as_deref());
                }
                Step::Remove => {
                    head = None;
                    session.queue(&[], None);
                }
                Step::Send => {
                    session.leave("prompt", head.take().as_deref());
                    session.queue(&[], None);
                }
                Step::Return(requested) => {
                    let occupied = head.is_some();
                    let returned = Command::Returned {
                        cmid: Some("prompt".into()),
                        first: true,
                        requested,
                        occupied,
                    };
                    if let Some(request) = session.apply(returned, at(0)) {
                        head = request.command;
                    }
                    session.queue(&[], head.as_deref());
                }
            }
            for command in &taken {
                let held = head.as_ref() == Some(command);
                prop_assert_eq!(session.knows(command), !held, "{}", command);
            }
        }
    }
}
