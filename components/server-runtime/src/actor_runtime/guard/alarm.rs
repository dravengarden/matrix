//! An alarm as it leaves Matrix, and whoever takes it. All words in it come from closed
//! lists, so no name, title or message of a person can be in it. The receiver has the
//! sentences.
use chrono::{DateTime, SecondsFormat};
use futures::future::BoxFuture;
use serde::Serialize;

use crate::actor_ledger::OwedAlarm;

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
    /// One that this release does not know.
    Other,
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

impl Alarm {
    pub(super) fn of(row: &OwedAlarm, home: &str) -> Self {
        let reason = Reason::read(&row.reason);
        let work = match reason {
            _ if !row.enforced => Work::Counted,
            Reason::Home | Reason::Slow => Work::Slowed,
            Reason::Lane if !row.from_actor => Work::Slowed,
            _ => Work::Waits,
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
        Self {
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
        }
    }

    pub(super) fn writer_stuck(home: &str, since_ms: i64) -> Self {
        Self::opened(Kind::WriterStuck, home, 0, since_ms)
    }

    fn opened(kind: Kind, home: &str, number: i64, at_ms: i64) -> Self {
        let incident = uuid(&format!("{kind:?}/{home}/{number}/{at_ms}"));
        let at = DateTime::from_timestamp_millis(at_ms)
            .unwrap_or_default()
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        Self {
            v: 1,
            id: uuid(&format!("{incident}/opened")),
            incident,
            home: home.into(),
            priority: Priority::P1,
            kind,
            state: "opened",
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

/// Takes alarms out of Matrix. It must use no actor, no effect and no ledger, and may
/// be asked for the same alarm again after it has accepted it.
pub trait Receiver: Send + Sync + 'static {
    fn deliver<'a>(&'a self, alarm: &'a Alarm) -> BoxFuture<'a, Answer>;
}
