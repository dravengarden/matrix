//! What the caller of a command knows and the session does not.

use serde::{Deserialize, Serialize};

use super::{Item, Kind};

/// What the caller observed for this command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    /// A prompt can leave now: the worker can be reached or started, the
    /// account admits it and there is memory.
    pub open: bool,
    /// The stored conversation cannot be read now.
    pub unread: bool,
    /// Which prompts the conversation takes.
    pub context: Context,
    /// Those of the message IDs in question that were used before.
    pub known: Vec<String>,
    /// Automatic prompts of this session, or of its account, wait for the owner.
    #[serde(default)]
    pub prompts_held: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Context {
    Open,
    /// Only the prompt with this message ID, if any.
    Held {
        except: Option<String>,
    },
    /// Another session took over. Completion notices that wait here belong to
    /// it, and everything else leaves as before.
    TakenOver,
}

impl Facts {
    pub(super) fn knows(&self, cmid: &str) -> bool {
        self.known.iter().any(|known| known == cmid)
    }
}

impl Context {
    pub(super) fn allows(&self, cmid: Option<&str>) -> bool {
        match self {
            Self::Open | Self::TakenOver => true,
            Self::Held { except } => cmid.is_some() && except.as_deref() == cmid,
        }
    }

    /// The same for one that waits in the queue.
    pub(super) fn lets_go(&self, item: &Item) -> bool {
        let elsewhere = *self == Self::TakenOver && item.kind == Kind::Notice;
        !elsewhere && self.allows(item.cmid.as_deref())
    }
}
