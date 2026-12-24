//! The actor decides about a row what `moved_session` decides about the row in
//! the main Store.
use crate::matrix_session_rules::work::{Look, Seen, WorkKind};

use super::super::managed_calls::moved_session::{
    self, Desk, Told,
    tests::{NOTICE, row, told_notice, waiting},
};
use super::*;
use serde_json::json;

/// Answers every command and every question in the same way.
struct Says {
    answer: Option<Answer>,
    state: NoticeState,
}

impl Desk for Says {
    async fn give(&self, _: &str, _: ToSession) -> Result<Option<Answer>> {
        Ok(self.answer)
    }

    async fn look(&self, _: &str, _: Look) -> Result<Seen> {
        Ok(Seen {
            notices: vec![self.state],
            ..Seen::default()
        })
    }
}

fn call() -> ActorCall<'static> {
    ActorCall {
        actor: "notices:parent",
        owner_scope: "owner",
        op_id: "op",
        now_ms: 2,
    }
}

fn standing() -> Entry {
    Entry {
        tell: Some(serde_json::to_string(&told_notice()).unwrap()),
        ..new(NOTICE.into(), "child:p".into())
    }
}

/// The entry after a report, and what the actor does besides.
fn report(entry: &Entry, report: &Report) -> Result<(bool, Decided)> {
    let delivered = Delivered::Message {
        from: "session:parent".into(),
        payload: serde_json::to_value(report)?,
    };
    let facts = Facts::One(Some(Box::new(entry.clone())));
    let decided = NoticeActor.apply(call(), None, ActorInput::Delivered(delivered), facts)?;
    Ok((decided.rows.is_some(), decided))
}

const STATES: [NoticeState; 8] = [
    NoticeState::Waiting,
    NoticeState::Sending,
    NoticeState::Sent { turn_over: false },
    NoticeState::Sent { turn_over: true },
    NoticeState::Unconfirmed,
    NoticeState::Dropped,
    NoticeState::Withdrawn,
    NoticeState::Unknown,
];

fn answers() -> Vec<Answer> {
    let refused = [
        Refusal::Trashed,
        Refusal::Reserved,
        Refusal::Deleted,
        Refusal::Closing,
        Refusal::NoLease,
    ];
    let mut all = vec![
        Answer::Granted {
            born_at_ms: 1,
            clear_generation: 0,
        },
        Answer::Kept,
        Answer::Ended,
        Answer::CleaningUp,
        Answer::Queued,
        Answer::Cleared,
        Answer::Withdrawn,
        Answer::Late,
        Answer::Taken,
        Answer::NeverStarted,
    ];
    all.extend(refused.map(|reason| Answer::Refused { reason }));
    all
}

/// Every answer to a `Tell`.
#[tokio::test]
async fn an_answer_means_the_same_as_in_the_main_store() {
    for answer in answers() {
        let (store, _dir) = waiting().await;
        let desk = Says {
            answer: Some(answer),
            state: NoticeState::Unknown,
        };
        let main = moved_session::tell(&desk, &store, "parent", told_notice(), 2).await;
        let (state, reason) = row(&store).await;
        let actor = report(
            &standing(),
            &Report::Told {
                notice: NOTICE.into(),
                answer,
                revision: 1,
            },
        );
        match (main, actor) {
            // The old loop comes back after an error, so both ask again.
            (main @ (Ok(Told::Later) | Err(_)), Ok((changed, decided))) => {
                assert!(matches!(answer, Answer::Refused { .. }), "{answer:?}");
                assert_eq!(main.is_ok(), answer == refused(Refusal::Reserved));
                assert!(!changed && decided.messages.is_empty(), "{answer:?}");
                assert_eq!(decided.wakes.len(), 1);
                assert_eq!(state, State::Enqueued);
            }
            (Ok(_), Ok(_)) => {
                let after = ended(&standing(), told(answer).unwrap().unwrap());
                assert_eq!((after.state, after.reason), (state, reason), "{answer:?}");
            }
            (Err(_), Err(_)) => assert_eq!(state, State::Enqueued),
            (Ok(_), Err(error)) => panic!("{answer:?}: {error}"),
        }
    }
}

const fn refused(reason: Refusal) -> Answer {
    Answer::Refused { reason }
}

/// What the actor writes for a state of the session.
fn ended(entry: &Entry, state: NoticeState) -> Notice {
    after(entry.clone(), state).unwrap().0.notice
}

/// Every state that the session can tell of.
#[tokio::test]
async fn a_state_means_the_same_as_in_the_main_store() {
    for state in STATES {
        let (store, _dir) = waiting().await;
        let desk = Says {
            answer: None,
            state,
        };
        let main = moved_session::tell(&desk, &store, "parent", told_notice(), 2).await;
        let stored = row(&store).await;
        let actor = report(
            &standing(),
            &Report::State {
                notice: NOTICE.into(),
                state,
                revision: 1,
            },
        );
        match state {
            NoticeState::Unknown => assert!(main.is_err() && actor.is_err()),
            // Both leave it to the transcript, which the main Store of this
            // test does not find.
            NoticeState::Sent { turn_over: true } => {
                assert!(main.is_err() && actor.unwrap().0);
                assert_eq!(ended(&standing(), state).state, State::Enqueued);
            }
            _ => {
                assert!(main.is_ok() && actor.is_ok());
                let after = ended(&standing(), state);
                assert_eq!((after.state, after.reason), stored, "{state:?}");
            }
        }
    }
}

/// Every answer to an `Untell`, for a result that was read.
#[tokio::test]
async fn a_withdrawal_ends_as_in_the_main_store() {
    let read = Because::Read.end();
    for answer in answers() {
        let (store, _dir) = waiting().await;
        let desk = Says {
            answer: Some(answer),
            state: NoticeState::Unknown,
        };
        let main = moved_session::untell(&desk, &store, "parent", NOTICE, read, 2).await;
        let entry = Entry {
            withdraw: Some(serde_json::to_string(&Because::Read).unwrap()),
            tell: None,
            ..standing()
        };
        let actor = report(
            &entry,
            &Report::Untold {
                notice: NOTICE.into(),
                answer,
                revision: 1,
            },
        );
        let stored = row(&store).await;
        match main {
            Ok(true) => {
                assert!(actor.unwrap().0);
                let after = ended(&entry, NoticeState::Withdrawn);
                assert_eq!((after.state, after.reason), stored);
                assert_eq!(stored.0, State::Consumed);
            }
            Ok(false) => {
                let (_, decided) = actor.unwrap();
                assert!(decided.messages.is_empty() && decided.wakes.is_empty());
                assert_eq!(stored.0, State::Enqueued);
            }
            Err(_) => {
                assert_eq!(stored.0, State::Enqueued);
                let again = matches!(answer, Answer::Refused { .. });
                assert_eq!(actor.is_ok(), again, "{answer:?}");
            }
        }
    }
}

/// Only the session of the notices is believed.
#[test]
fn another_session_cannot_report() {
    let payload = json!(Report::State {
        notice: NOTICE.into(),
        state: NoticeState::Dropped,
        revision: 1
    });
    for from in ["session:other", "parent", "notices:parent"] {
        let delivered = Delivered::Message {
            from: from.into(),
            payload: payload.clone(),
        };
        let facts = Facts::One(Some(Box::new(standing())));
        let decided = NoticeActor.apply(call(), None, ActorInput::Delivered(delivered), facts);
        assert!(decided.is_err(), "{from}");
    }
}

/// A `Tell` that nobody can receive was certainly not sent. An `Untell` says
/// nothing about it.
#[test]
fn undelivered_mail_ends_only_what_was_never_taken() {
    let lease = Work {
        kind: WorkKind::Call,
        id: "c".into(),
    };
    let tell = ToSession::Tell {
        notice: NOTICE.into(),
        text: "done".into(),
        source: NoticeSource::ManagedCall,
        clear_generation: Some(0),
        ends: Some(lease),
    };
    let untell = ToSession::Untell {
        notice: NOTICE.into(),
    };
    for (command, ends) in [(tell, true), (untell, false)] {
        let message = Message {
            operation: "o".into(),
            command,
        };
        let delivered = Delivered::Undelivered {
            recipient: "session:parent".into(),
            reason: "deleted".into(),
            payload: json!(message),
        };
        let facts = Facts::One(Some(Box::new(standing())));
        let input = ActorInput::Delivered(delivered);
        let decided = NoticeActor.apply(call(), None, input, facts).unwrap();
        assert_eq!(decided.rows.is_some(), ends);
    }
}

/// Reports overtake each other, and a notice that did not leave waits again.
/// Only a newer report counts, and a refusal always does.
#[test]
fn an_older_report_says_nothing() {
    let state = |state, revision| Report::State {
        notice: NOTICE.into(),
        state,
        revision,
    };
    let entry = Entry {
        revision: 3,
        ..standing()
    };
    for revision in 0..=3 {
        for old in STATES {
            let (changed, decided) = report(&entry, &state(old, revision)).unwrap();
            assert!(!changed && decided.messages.is_empty(), "{old:?}");
        }
        let (changed, _) = report(
            &entry,
            &Report::Untold {
                notice: NOTICE.into(),
                answer: Answer::Withdrawn,
                revision,
            },
        )
        .unwrap();
        assert!(!changed);
    }
    assert!(report(&entry, &state(NoticeState::Withdrawn, 4)).unwrap().0);
    let refused = Report::Told {
        notice: NOTICE.into(),
        answer: refused(Refusal::NoLease),
        revision: 0,
    };
    let (changed, decided) = report(&entry, &refused).unwrap();
    assert!(!changed);
    assert_eq!(decided.wakes.len(), 1, "it asks again");
}

/// Taken back while it was on its way. It is withdrawn if it did not leave
/// after all, and only then.
#[test]
fn late_is_not_the_last_word() {
    let asked = Entry {
        withdraw: Some(serde_json::to_string(&Because::Read).unwrap()),
        revision: 2,
        tell: None,
        ..standing()
    };
    // It carries the revision of a state that it does not name. The report of
    // that state may come later, and still counts.
    let late = Report::Untold {
        notice: NOTICE.into(),
        answer: Answer::Late,
        revision: 3,
    };
    let state = |state| Report::State {
        notice: NOTICE.into(),
        state,
        revision: 3,
    };
    let mut turn = Turn::new(call(), Notices::default()).unwrap();
    turn.reported(asked.clone(), late).unwrap();
    assert!(turn.changes.is_empty() && turn.out.messages.is_empty());
    turn.reported(asked.clone(), state(NoticeState::Unconfirmed))
        .unwrap();
    let Some(Change::Update(entry)) = turn.changes.pop() else {
        panic!("nobody knows whether it left")
    };
    // The result was read, so it does not matter whether the notice arrived.
    assert_eq!(entry.notice.state, State::Consumed);
    turn.reported(asked, state(NoticeState::Withdrawn)).unwrap();
    let Some(Change::Update(entry)) = turn.changes.pop() else {
        panic!("it ended")
    };
    assert_eq!(entry.notice.state, State::Consumed);
    assert_eq!(entry.notice.reason.as_deref(), Some("result_read"));
    assert!(turn.out.messages.is_empty());
}

/// As `mark_call_notice_consumed` does. Being out of date is not the same as
/// having read the result.
#[test]
fn a_result_that_was_read_settles_its_notice() {
    for state in [State::Accepted, State::Unknown, State::Consumed] {
        for (because, reason) in [
            (Because::Read, Some("result_read")),
            (Because::Stopped, Some("stopped_by_caller")),
            (Because::OutOfDate, None),
        ] {
            let mut entry = standing();
            entry.notice.state = state;
            entry.notice.reason = Some("before".into());
            let mut turn = Turn::new(call(), Notices::default()).unwrap();
            turn.untell(NOTICE.into(), "child:p".into(), because, Some(entry))
                .unwrap();
            assert!(turn.out.messages.is_empty(), "nobody has to take it back");
            let changed = turn.changes.pop();
            let reason = reason.filter(|_| state != State::Consumed);
            match (reason, changed) {
                (None, None) => {}
                (Some(reason), Some(Change::Update(entry))) => {
                    assert_eq!(entry.notice.state, State::Consumed);
                    assert_eq!(entry.notice.reason.as_deref(), Some(reason));
                }
                _ => panic!("{state:?} {reason:?}"),
            }
        }
    }
}
