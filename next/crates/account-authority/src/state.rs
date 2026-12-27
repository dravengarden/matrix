//! What is known about one account, as it is stored.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::policy::{Lift, Place};

/// The time an operation happens. `up_ms` is never set by anybody, unlike the
/// time of day, which only ends holds that were made before a reboot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Now {
    /// Which boot of the machine this is. `None` if it does not tell.
    pub boot: Option<String>,
    pub up_ms: u64,
    pub day_ms: u64,
}

/// A time in the past.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    /// Of which opening of the account.
    pub run: u64,
    pub boot: Option<String>,
    pub up_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// Nobody said. It is treated as somebody else's.
    Unknown,
    Old,
    Moving,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hold {
    /// Names this very hold; a renewed one has another.
    pub id: u64,
    pub reason: String,
    pub lift: Lift,
    /// It closes only this group.
    pub group: Option<String>,
    /// The sign-in that was refused, for [`Lift::Login`].
    pub login: Option<Login>,
    pub since: Stamp,
    /// For [`Lift::Time`], from `since`.
    pub for_ms: u64,
    /// The same end by the time of day.
    pub until_day_ms: u64,
}

/// A sign-in on one Machine. Its generation grows with each new one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub machine: String,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Of a worker.
    Start,
    /// Something a worker works on until it ends.
    Turn,
    /// Something more for a turn that runs.
    More,
    /// A person's question beside the turn.
    Aside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// Somebody who is signed in did this just now. The caller has proof.
    Person,
    /// An agent or another program sends it for somebody.
    Program,
    /// A timer, a schedule or a notice.
    Unasked,
}

/// One thing that is to be sent once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    pub id: String,
    /// Grows with every new attempt for the account, in all its sessions.
    pub number: u64,
    pub session: String,
    pub kind: Kind,
    /// The number of the start of the worker that is to get it. `None` only
    /// for a start.
    pub worker: Option<u64>,
    pub by: By,
    pub place: Place,
    /// The generation of the sign-in that the worker uses or will use.
    pub login: u64,
    /// The usage groups it draws on. `None` if that is not known.
    pub groups: Option<BTreeSet<String>>,
    /// The last writer on that Machine asks [`crate::confirm`].
    pub confirms: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Admitted. Whether a byte left is known only to the running process.
    Reserved,
    /// All of it is in the stream.
    Sent,
    /// It may have been sent. Only evidence or a person settles it.
    Unknown,
    /// The worker has it.
    Began,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub attempt: Attempt,
    pub stage: Stage,
    /// It had to wait for its turn, and so do others until it is sent.
    pub paced: bool,
    pub at: Stamp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// The highest number admitted. Nothing up to it is admitted again.
    pub last: u64,
    pub start: Option<Entry>,
    pub turn: Option<Entry>,
    pub more: Option<Entry>,
    pub aside: Option<Entry>,
    /// What the old owner sent for it, with an open outcome.
    pub carried: BTreeSet<String>,
    pub used: Used,
    /// Turns in a row that nobody asked for.
    pub unasked: u32,
    /// Failures since a person last sent something.
    pub failed: u32,
    /// The opening in which a person started it during a crash loop.
    pub person_run: Option<u64>,
}

impl Session {
    pub(crate) fn slot(&mut self, kind: Kind) -> &mut Option<Entry> {
        match kind {
            Kind::Start => &mut self.start,
            Kind::Turn => &mut self.turn,
            Kind::More => &mut self.more,
            Kind::Aside => &mut self.aside,
        }
    }

    pub(crate) fn entry(&self, kind: Kind) -> Option<&Entry> {
        match kind {
            Kind::Start => self.start.as_ref(),
            Kind::Turn => self.turn.as_ref(),
            Kind::More => self.more.as_ref(),
            Kind::Aside => self.aside.as_ref(),
        }
    }

    /// Nothing of it runs or is open.
    pub(crate) fn idle(&self) -> bool {
        self.start.is_none()
            && self.turn.is_none()
            && self.more.is_none()
            && self.aside.is_none()
            && self.carried.is_empty()
    }
}

/// Points that were used, as the time until all are back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Used {
    pub ms: u64,
    pub at: Option<Stamp>,
    /// All were used. Only a person gives them back.
    pub spent: bool,
}

/// While the account recovers each session has its first turn in turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Round {
    /// When somebody last waited.
    pub wanted: Stamp,
    pub had: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reported {
    /// The worker has it.
    Began,
    /// It is proven that no byte arrived.
    NotWritten,
    /// The worker or the turn is over, or a person settled the attempt.
    Ended,
    /// It is over, with an error.
    Failed,
    /// It is over, and the end may hide a refusal.
    Unclear,
}

/// What became of exactly one attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub session: String,
    pub id: String,
    pub number: u64,
    pub what: Reported,
}

/// A refusal of the Provider, by its closed name, never by its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    pub name: String,
    /// The sign-in that was refused, if it is known.
    pub login: Option<Login>,
    /// The usage group, if only that is refused.
    pub group: Option<String>,
    /// How long the Provider says it lasts.
    pub for_ms: Option<u64>,
}

/// Something of the old owner whose outcome is open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub session: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CarriedHold {
    pub reason: String,
    pub group: Option<String>,
    /// `None`: until a person lifts it.
    pub for_ms: Option<u64>,
}

/// What the old owner knew about a session that moves with the account.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CarriedSession {
    pub points_used: Option<u32>,
    pub unasked: Option<u32>,
    pub failed: Option<u32>,
}

/// What the old owner knew. What is missing counts as the worst.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Carried {
    /// Holds and blocks.
    pub holds: Option<Vec<CarriedHold>>,
    /// Usage limits with their ends.
    pub usage_limits: Option<Vec<CarriedHold>>,
    /// The Provider asked for a verification that nobody has finished.
    pub verification_open: Option<bool>,
    /// What the outside said last. It has to say it again after a restart.
    pub admitted: Option<bool>,
    /// A Machine may still have to be told to stop.
    pub stops_open: Option<bool>,
    pub logins: Vec<Login>,
    pub starts_last_hour: Option<u32>,
    pub points_used: Option<u32>,
    pub asides_last_hour: Option<u32>,
    pub aside_unclear: Option<bool>,
    pub sessions: Option<BTreeMap<String, CarriedSession>>,
}

/// A handover takes the first five in this order. Nobody starts in between.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// The old owner starts nothing any more.
    Disabled {
        proof: String,
    },
    TurnsEnded {
        proof: String,
    },
    Uncertain {
        items: Vec<Item>,
    },
    Recorded {
        carried: Carried,
    },
    Enabled,
    /// Back to the old owner, from any point at which nothing is open here.
    GivenBack,
    /// No handover: the account is used here with a sign-in of its own.
    OwnLogin {
        approval: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub schema: String,
    /// Of the stored copy.
    pub rev: u64,
    pub owner: Owner,
    /// The steps of the handover so far.
    pub steps: Vec<Step>,
    /// Counts the openings.
    pub run: u64,
    pub opened: Option<Stamp>,
    /// The last opening was closed on purpose.
    pub closed: bool,
    pub crashes: Vec<Stamp>,
    pub looping: bool,
    pub next_hold: u64,
    pub holds: Vec<Hold>,
    pub admitted: Option<bool>,
    /// By Machine. One that was signed out keeps its generation.
    pub logins: BTreeMap<String, SignedIn>,
    pub last_start: Option<Stamp>,
    pub starts: Vec<Stamp>,
    pub used: Used,
    pub last_unasked: Option<Stamp>,
    /// When something that somebody asked for last waited for its turn.
    pub waited: Option<Stamp>,
    pub asides: Vec<Stamp>,
    pub aside_failed: Option<Stamp>,
    pub aside_unclear: bool,
    pub round: Option<Round>,
    pub sessions: BTreeMap<String, Session>,
    /// The highest number of a session that was forgotten.
    pub floor: u64,
    /// The old owner told nothing about its sessions, so a session that is
    /// new here has no points until a person sends something.
    pub strangers: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedIn {
    pub generation: u64,
    pub usable: bool,
}

pub(crate) const SCHEMA: &str = "account-authority/v1";

impl Default for State {
    /// An account nobody knows: nothing is allowed.
    fn default() -> Self {
        Self {
            schema: SCHEMA.into(),
            rev: 0,
            owner: Owner::Unknown,
            steps: Vec::new(),
            run: 0,
            opened: None,
            closed: true,
            crashes: Vec::new(),
            looping: false,
            next_hold: 1,
            holds: Vec::new(),
            admitted: None,
            logins: BTreeMap::new(),
            last_start: None,
            starts: Vec::new(),
            used: Used::default(),
            last_unasked: None,
            waited: None,
            asides: Vec::new(),
            aside_failed: None,
            aside_unclear: false,
            round: None,
            sessions: BTreeMap::new(),
            floor: 0,
            strangers: false,
        }
    }
}

impl State {
    /// # Errors
    /// The bytes are not a state of this version.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let state: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        if state.schema != SCHEMA {
            return Err(format!("schema: expected {SCHEMA}, got {}", state.schema));
        }
        Ok(state)
    }

    pub(crate) fn stamp(&self, now: &Now) -> Stamp {
        Stamp {
            run: self.run,
            boot: now.boot.clone(),
            up_ms: now.up_ms,
        }
    }

    /// How long ago `at` was, at least. The time before a reboot cannot be
    /// compared, so only the time since the account was opened counts.
    pub(crate) fn since(&self, at: &Stamp, now: &Now) -> u64 {
        if at.run == self.run || (at.boot.is_some() && at.boot == now.boot) {
            return now.up_ms.saturating_sub(at.up_ms);
        }
        self.open_for(now)
    }

    pub(crate) fn open_for(&self, now: &Now) -> u64 {
        self.opened
            .as_ref()
            .map_or(0, |at| now.up_ms.saturating_sub(at.up_ms))
    }
}
