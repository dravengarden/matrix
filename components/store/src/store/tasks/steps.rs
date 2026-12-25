//! What the host may tell the actor `task:<id>` about a command or a browser that has
//! moved. The actor is in the server.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::browsers::Browser;
use crate::store::background_commands::SettleBackgroundCommand;

/// What became of a command. The Machine it runs on has said so.
#[derive(Clone, Debug)]
pub enum Step {
    /// Its session keeps the lease, so it may start.
    Start,
    /// The caller knows that the start was refused.
    Heard,
    Running {
        machine: String,
        started_at_ms: i64,
        deadline_ms: i64,
    },
    /// Somebody wants it to stop, or its conversation was cleared.
    Stop,
    Settle(Box<SettleBackgroundCommand>),
    /// Nothing of it is left on the Machine.
    Clean,
    /// The caller has read the result.
    Read,
    /// The caller has stopped it.
    StoppedByCaller,
}

/// A change that the owner asked for. The same request gets the same answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub operation: String,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Nobody else finds the browser.
    pub owner: String,
    pub change: Change,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Create {
        request: Request,
        label: String,
        machine: String,
        instance: String,
        start_url: Option<String>,
        folder: Option<String>,
        position: i64,
    },
    /// What is left out stays.
    Update {
        request: Request,
        revision: u64,
        label: Option<String>,
        folder: Option<Folder>,
        position: Option<i64>,
    },
    /// Begin to delete it. It goes away once the Machine has confirmed.
    Delete {
        request: Request,
        revision: u64,
    },
    /// The Machine has confirmed this deletion.
    Deleted {
        revoke_operation: String,
    },
    /// Begin to clear its data.
    Reset {
        request: String,
        profile_revision: u64,
    },
    /// The Machine has answered this request.
    ResetSettled {
        request: String,
        profile_revision: Option<u64>,
    },
    Profile {
        revision: u64,
    },
    /// The one visit of its start page. Only the first one may go there.
    ClaimStart,
}

/// None is the top level.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", content = "value", rename_all = "snake_case")]
pub enum Answer {
    /// Done now, or by the same request before.
    Done(Value),
    Refused(String),
    /// It has another revision than the owner knew.
    Conflict(Box<Browser>),
    /// Whether this was the first.
    Claimed(bool),
    /// The browser with the request that is pending.
    Pending(Box<Browser>),
}

impl Change {
    /// The request of the owner. The other changes come from the host.
    #[must_use]
    pub const fn request(&self) -> Option<&Request> {
        match self {
            Self::Create { request, .. }
            | Self::Update { request, .. }
            | Self::Delete { request, .. } => Some(request),
            _ => None,
        }
    }
}
