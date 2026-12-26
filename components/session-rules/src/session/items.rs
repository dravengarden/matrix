//! Queue items and drafts.

use serde::{Deserialize, Serialize};

use super::super::request::Request;

/// Who wrote or triggered a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "actor", rename_all = "snake_case")]
pub enum Origin {
    Owner,
    Automation,
    Peer {
        from_session: String,
    },
    /// The Controller itself.
    Controller {
        source: String,
    },
}

impl Origin {
    #[must_use]
    pub fn controller(source: &str) -> Self {
        Self::Controller {
            source: source.to_owned(),
        }
    }

    #[must_use]
    pub const fn is_owner(&self) -> bool {
        matches!(self, Self::Owner)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Somebody wrote it.
    Prompt,
    /// A wakeup or a scheduled draft that came due.
    Timer,
    /// A completion notice.
    Notice,
    /// A draft of a prompt that may have been sent before. Only a person sends
    /// it, under a new message ID.
    Recovery,
    /// The superagent wrote it. It never waits and never comes back.
    Supervised,
}

impl Kind {
    /// A prompt that nobody asked for now.
    #[must_use]
    pub const fn unasked(self) -> bool {
        matches!(self, Self::Timer | Self::Notice)
    }
}

/// What a command brings along as text. The text itself stays with the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Text {
    Given,
    /// Neither text nor attachments.
    Empty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Queue,
    Front,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub at_ms: i64,
    pub delivery: Delivery,
    pub by: Option<Origin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub cmid: Option<String>,
    pub kind: Kind,
    pub origin: Option<Origin>,
    pub by: Option<Origin>,
    pub schedule: Option<Schedule>,
    /// Somebody asked to send it now and it had to wait. Only the head has one.
    pub request: Option<Request>,
}

impl Item {
    /// Its text is not the one that its message ID was given for any more.
    pub(super) fn detach(&mut self) {
        self.cmid = None;
        self.kind = Kind::Prompt;
    }
}

/// A prompt that left and came back unsent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameBack {
    pub id: String,
    /// What sent it back goes away by itself, or nothing refused it at all.
    /// Any other refusal is lasting: only a person, or a change of the queue or
    /// the turn, offers the prompt again. Lasting as well if nobody knows.
    #[serde(default)]
    pub passes: bool,
    /// What it waits for, if that goes away by itself. Of the lasting refusals only
    /// [`request::NOT_STORED`](crate::request::NOT_STORED) stays here.
    #[serde(default)]
    pub reason: Option<String>,
}

/// An item and the operation that steers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Steered {
    pub id: String,
    pub operation: String,
    /// Its sender took it back meanwhile. It goes if the agent did not get it.
    #[serde(default)]
    pub cancelled: bool,
    /// The agent showed it meanwhile, from this message or from an earlier attempt.
    /// It never leaves by itself again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shown: bool,
}

/// A message that was to end a turn, and whose sender is gone. It may have
/// arrived, so only a person ends its hold.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unresolved {
    /// The item that the message was made of. It is steered until then.
    #[serde(default)]
    pub row: Option<String>,
}

/// The item somebody holds open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Editor {
    pub id: String,
    pub token: Option<String>,
}

/// Sort by the given order. Items it does not name keep their order, last.
pub(super) fn reorder(items: &mut [Item], order: &[String]) {
    items.sort_by_key(|item| {
        order
            .iter()
            .position(|id| *id == item.id)
            .unwrap_or(usize::MAX)
    });
}

pub(super) fn position(items: &[Item], id: &str) -> Option<usize> {
    items.iter().position(|item| item.id == id)
}

pub(super) fn has_cmid(items: &[Item], cmid: &str) -> bool {
    items.iter().any(|item| item.cmid.as_deref() == Some(cmid))
}
