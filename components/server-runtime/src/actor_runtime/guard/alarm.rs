//! An alarm as it leaves Matrix, and whoever takes it. All words in it come from closed
//! lists, so no name, title or message of a person can be in it. The receiver has the
//! sentences.
use chrono::{DateTime, SecondsFormat};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::actor_ledger::OwedAlarm;

const OPENED: &str = "opened";
const RESOLVED: &str = "resolved";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Priority {
    /// Act now: the Home or its protection does not work.
    P1,
    /// Act today: some work waits, the rest goes on.
    P2,
    /// For information.
    P3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    WorkHeld,
    WriterStuck,
    /// A person has to choose its store.
    DomainUnavailable,
}

/// What became of the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Work {
    /// Until the owner releases it.
    Waits,
    /// It goes on by itself, slowly.
    Slowed,
    /// Nothing happened to it. The guard only counts yet.
    Counted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Lane,
    NewActors,
    Home,
    Prompts,
    Attempts,
    FailedTurns,
    Starts,
    Slow,
    WriterStuck,
    HoldsUnavailable,
    MachinesUnavailable,
    /// One that this release does not know.
    Other,
}

/// A domain that has no store while nobody knows which one is right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unavailable {
    Holds,
    Machines,
}

impl Unavailable {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Holds => "holds",
            Self::Machines => "machines",
        }
    }
}

impl Reason {
    fn read(reason: &str) -> Self {
        match reason {
            "lane" => Self::Lane,
            "new_actors" => Self::NewActors,
            "home" => Self::Home,
            "prompts" => Self::Prompts,
            "attempts" => Self::Attempts,
            "failed_turns" => Self::FailedTurns,
            "starts" => Self::Starts,
            "slow" => Self::Slow,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Target {
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// A number. It says nothing outside this Home.
    pub alias: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub pending: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Alarm {
    pub v: u8,
    /// The same at every try, also after a restart, so that a receiver can drop a copy.
    pub id: String,
    /// The same for the whole life of what happened.
    pub incident: String,
    pub home: String,
    pub priority: Priority,
    pub kind: Kind,
    pub state: &'static str,
    pub target: Target,
    pub reason: Reason,
    pub work: Work,
    pub counts: Counts,
    pub opened_at: String,
    pub at: String,
}

/// What it takes to know an alarm about the writer again.
#[derive(Deserialize)]
pub(super) struct Left {
    id: String,
    home: String,
    state: String,
    opened_at: String,
    at: String,
}

impl Alarm {
    pub(super) fn of(row: &OwedAlarm, home: &str) -> Self {
        let reason = Reason::read(&row.reason);
        let work = match (row.enforced, row.waits) {
            (false, _) => Work::Counted,
            (true, true) => Work::Waits,
            (true, false) => Work::Slowed,
        };
        let priority = match (work, reason) {
            (Work::Counted, _) => Priority::P3,
            (_, Reason::Home) => Priority::P1,
            (Work::Slowed, _) => Priority::P3,
            (Work::Waits, _) => Priority::P2,
        };
        let target = match reason {
            Reason::Home | Reason::NewActors => "home",
            _ if row.session_id.is_some() => "session",
            _ => "lane",
        };
        let alarm = Self::opened(Kind::WorkHeld, home, row.id, row.held_at_ms);
        let begun = Self {
            priority,
            target: Target {
                kind: target,
                ..alarm.target
            },
            reason,
            work,
            counts: Counts {
                pending: row.pending,
            },
            ..alarm
        };
        match row.ended_at_ms {
            Some(at_ms) => begun.ended(at_ms),
            None => begun,
        }
    }

    /// About the protection itself, so it always has a place in a list.
    pub(super) const fn is_first(&self) -> bool {
        matches!(self.kind, Kind::WriterStuck | Kind::DomainUnavailable)
    }

    pub(super) fn is_end(&self) -> bool {
        self.state == RESOLVED
    }

    /// The end of the same incident, with an ID of its own.
    pub(super) fn ended(self, at_ms: i64) -> Self {
        Self {
            id: uuid(&format!("{}/{RESOLVED}", self.incident)),
            state: RESOLVED,
            at: time(at_ms),
            ..self
        }
    }

    pub(super) fn writer_stuck(home: &str, since_ms: i64) -> Self {
        Self::opened(Kind::WriterStuck, home, 0, since_ms)
    }

    pub(super) fn unavailable(home: &str, domain: Unavailable, since_ms: i64) -> Self {
        let (number, reason) = match domain {
            Unavailable::Holds => (1, Reason::HoldsUnavailable),
            Unavailable::Machines => (2, Reason::MachinesUnavailable),
        };
        Self {
            reason,
            ..Self::opened(Kind::DomainUnavailable, home, number, since_ms)
        }
    }

    /// One that was written down before. None if it is about something else, or not from
    /// here: every word of it must come from this program.
    pub(super) fn read(left: &Left) -> Option<Self> {
        let ms = |at: &str| Some(DateTime::parse_from_rfc3339(at).ok()?.timestamp_millis());
        let alarm = Self::writer_stuck(&left.home, ms(&left.opened_at)?);
        let alarm = if left.state == RESOLVED {
            alarm.ended(ms(&left.at)?)
        } else {
            alarm
        };
        (alarm.id == left.id).then_some(alarm)
    }

    fn opened(kind: Kind, home: &str, number: i64, at_ms: i64) -> Self {
        let incident = uuid(&format!("{kind:?}/{home}/{number}/{at_ms}"));
        let at = time(at_ms);
        Self {
            v: 1,
            id: uuid(&format!("{incident}/{OPENED}")),
            incident,
            home: home.into(),
            priority: Priority::P1,
            kind,
            state: OPENED,
            target: Target {
                kind: "home",
                alias: number.to_string(),
            },
            reason: Reason::WriterStuck,
            work: Work::Waits,
            counts: Counts { pending: 0 },
            opened_at: at.clone(),
            at,
        }
    }
}

fn time(at_ms: i64) -> String {
    DateTime::from_timestamp_millis(at_ms)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// A UUID that only depends on `text`.
fn uuid(text: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(format!("matrix alarm/{text}"));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes)
        .into_uuid()
        .to_string()
}

/// What a receiver says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It has the alarm, and Matrix may forget it.
    Accepted,
    /// It lies ready for somebody who comes for it, and nobody has said yet that he has
    /// it. This is no failure: ask again at the next look.
    Ready,
    /// Not now. This is also the answer when nothing is known, such as after a crash.
    Retry(NotNow),
    /// Never in this form.
    Rejected(Never),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotNow {
    Unreachable,
    Timeout,
    Quota,
    /// It ended without an answer that can be read.
    Broken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Never {
    Invalid,
    Unauthorized,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The ledger was read.
    Ledger,
    /// `works`: this process has written to the ledger, and none of its alarms about the
    /// writer is open. So one of an earlier process is over.
    Writer { works: bool },
    /// An alarm about a domain was offered. This says nothing about the ledger.
    Domains,
}

/// Takes alarms out of Matrix. It must use no actor, no effect and no ledger, and may
/// be asked for the same alarm again after it has accepted it.
pub trait Receiver: Send + Sync + 'static {
    fn deliver<'a>(&'a self, alarm: &'a Alarm) -> BoxFuture<'a, Answer>;

    /// The alarm about the writer that an earlier process left with it. No ledger has
    /// that one.
    fn left(&self) -> Option<Alarm> {
        None
    }

    /// After each look for alarms, also when there are none. For a receiver that others
    /// read.
    fn looked(&self, _look: Look) {}
}
