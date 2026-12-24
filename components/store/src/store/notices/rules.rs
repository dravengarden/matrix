//! How the rows of a transcript settle the notices of its session. Decisions
//! only. They are those of `project_events_sqlite` for a session whose actor
//! sends its notices; `transcript/tests/notices.rs` compares the two.
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{
    agent_model::{Event, NoticeKind, Status, is_tracked_notice_cmid},
    model::Envelope,
    store::{
        ECHO_UNREADABLE, NoticeDeliveryState as State, is_completed_turn_stop_reason,
        managed_calls::echo_origin_compatible,
    },
};

/// Nobody knows whether the prompt arrived. Final for sending.
pub const UNCONFIRMED: &str = "dispatch_unconfirmed";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// The message ID of its prompt and echo.
    pub delivery: String,
    pub state: State,
    pub echo_seq: Option<u64>,
    pub reason: Option<String>,
}

/// What a row of the transcript can say about notices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Step {
    /// A prompt that did not go into a running turn.
    Prompt {
        seq: u64,
        cmid: Option<String>,
        /// The echo carries the origin that a notice of its kind needs.
        proven: bool,
    },
    TurnEnd {
        seq: u64,
        completed: bool,
    },
    WorkerStopped {
        seq: u64,
    },
    /// This release cannot decode the row.
    Unreadable {
        seq: u64,
        cmid: Option<String>,
        /// It may be an echo: it is not known to end a turn or a worker.
        echo: bool,
    },
}

/// The later event that asks whether the turn of a notice was over before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asks {
    /// It may be one more block of the notice.
    UntaggedPrompt,
    /// It may end the turn of the notice.
    TurnEnd,
}

/// Whether the turn of the notice that echoed at `echo_seq` was over before
/// `seq`. Rows do not change, so an answer stays true.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Question {
    pub delivery: String,
    pub echo_seq: u64,
    pub seq: u64,
    pub asks: Asks,
}

pub type Answers = HashMap<Question, bool>;

impl Step {
    /// None if the event says nothing about notices.
    #[must_use]
    pub fn of(envelope: &Envelope) -> Option<Self> {
        let seq = envelope.seq;
        match &envelope.event {
            Event::Update { update } => {
                let text = |path| update.pointer(path).and_then(serde_json::Value::as_str);
                if text("/sessionUpdate") != Some("user_message_chunk")
                    || text("/_meta/cowboyDelivery") == Some("current_turn")
                {
                    return None;
                }
                let named = update.get("promptOrigin").is_some_and(|o| !o.is_null());
                let kind = envelope.cmid.as_deref().and_then(NoticeKind::from_cmid);
                Some(Self::Prompt {
                    seq,
                    cmid: envelope.cmid.clone(),
                    proven: kind.is_some_and(|kind| {
                        echo_origin_compatible(kind, update) && (named || !kind.rebindable())
                    }),
                })
            }
            Event::TurnEnd { stop_reason, .. } => Some(Self::TurnEnd {
                seq,
                completed: is_completed_turn_stop_reason(stop_reason),
            }),
            Event::Lifecycle {
                status: Status::Crashed | Status::Interrupted | Status::Exited,
                ..
            } => Some(Self::WorkerStopped { seq }),
            _ => None,
        }
    }
}

impl Notice {
    fn settle(&mut self, state: State, reason: Option<&str>) {
        self.state = state;
        self.reason = reason.map(str::to_owned);
    }

    /// It arrived before `seq`, and its turn has not ended.
    fn runs_before(&self, seq: u64) -> bool {
        self.state == State::Accepted && self.echo_seq.is_some_and(|echo| echo < seq)
    }

    fn unknown_because(&self, reasons: &[&str]) -> bool {
        self.state == State::Unknown
            && (self.reason.as_deref()).is_some_and(|reason| reasons.contains(&reason))
    }

    /// Whether a row of the transcript can still change it.
    #[must_use]
    pub fn follows(&self) -> bool {
        matches!(self.state, State::Enqueued | State::Accepted)
            || self.unknown_because(&[
                UNCONFIRMED,
                ECHO_UNREADABLE,
                "worker_stopped",
                "turn_unconfirmed",
            ])
    }

    /// The recovery of a start, or a row of the transcript, still goes on with it.
    #[must_use]
    pub fn unsettled(&self) -> bool {
        matches!(self.state, State::Enqueued | State::Accepted)
            || self.unknown_because(&[UNCONFIRMED])
            || (self.echo_seq.is_some()
                && self.unknown_because(&["worker_stopped", "turn_unconfirmed"]))
    }

    /// End it as its session said. Only one without an echo: what the
    /// transcript shows counts more.
    pub fn end(&mut self, state: State, reason: &str) -> bool {
        let waits = self.state == State::Enqueued && self.echo_seq.is_none();
        if waits {
            self.settle(state, Some(reason));
        }
        waits
    }

    /// The caller knows the result, so it does not matter any more what became
    /// of the notice. One that may still be sent has to be taken back first.
    pub fn known(&mut self, reason: &str) {
        if matches!(self.state, State::Accepted | State::Unknown) {
            self.settle(State::Consumed, Some(reason));
        }
    }

    /// The conversation was cleared while its turn ran.
    pub fn clear(&mut self) {
        if self.state == State::Accepted {
            self.settle(State::Unknown, Some("transcript_cleared"));
        }
    }

    fn echo(&mut self, seq: u64) {
        let open = self.state == State::Enqueued;
        if open || self.unknown_because(&[UNCONFIRMED, ECHO_UNREADABLE]) {
            self.settle(State::Accepted, None);
            self.echo_seq.get_or_insert(seq);
        }
    }

    fn unreadable(&mut self, seq: u64, cmid: Option<&str>, echo: bool) {
        if self.runs_before(seq) {
            self.settle(State::Unknown, Some("turn_unconfirmed"));
        } else if echo && self.state == State::Enqueued && cmid == Some(&self.delivery) {
            self.settle(State::Unknown, Some(UNCONFIRMED));
        }
    }
}

/// Settle the notices of one session by one row. Questions without an answer
/// come back; the notices are void then, and the caller starts again.
pub fn project(notices: &mut [Notice], step: &Step, known: &Answers) -> Vec<Question> {
    let mut open = Vec::new();
    let mut ended = |notice: &Notice, seq, asks| {
        let question = Question {
            delivery: notice.delivery.clone(),
            echo_seq: notice.echo_seq.unwrap_or_default(),
            seq,
            asks,
        };
        known.get(&question).copied().unwrap_or_else(|| {
            open.push(question);
            false
        })
    };
    for notice in notices {
        match step {
            Step::Prompt { seq, cmid, proven } => {
                let own = cmid.as_deref() == Some(notice.delivery.as_str());
                if !own && notice.runs_before(*seq) {
                    let other = cmid.is_some() || ended(notice, *seq, Asks::UntaggedPrompt);
                    if other {
                        notice.settle(State::Unknown, Some("superseded_by_user_turn"));
                    }
                }
                if own && *proven && cmid.as_deref().is_some_and(is_tracked_notice_cmid) {
                    notice.echo(*seq);
                }
            }
            Step::TurnEnd { seq, completed } => {
                let later = *completed
                    && notice.unknown_because(&["worker_stopped", "turn_unconfirmed"])
                    && notice.echo_seq.is_some_and(|echo| echo < *seq);
                if notice.runs_before(*seq) && !completed {
                    notice.settle(State::Unknown, Some("turn_not_completed"));
                } else if notice.runs_before(*seq) || (later && !ended(notice, *seq, Asks::TurnEnd))
                {
                    notice.settle(State::Consumed, Some("turn_completed"));
                }
            }
            Step::WorkerStopped { seq } => {
                if notice.runs_before(*seq) {
                    notice.settle(State::Unknown, Some("worker_stopped"));
                }
            }
            Step::Unreadable { seq, cmid, echo } => {
                notice.unreadable(*seq, cmid.as_deref(), *echo);
            }
        }
    }
    open
}
