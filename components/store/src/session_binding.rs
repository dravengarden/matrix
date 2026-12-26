//! What ties a session to its worker: the release it runs on, its login, where it
//! runs, and the conversation the agent has. Today these are columns of `sessions`
//! and settings, each with a writer of its own. This is the same as one value, and
//! what a change does to it.

use serde_json::Value;

use crate::model::settings_keys as keys;

pub mod rows;
pub mod workers;

/// The columns of `sessions` that belong to it.
pub const COLUMNS: &[&str] = &[
    "provider_version",
    "provider_generation_digest",
    "provider_behavior",
    "provider_auth_generation",
    "execution_binding",
    "cwd",
    "agent_session_id",
    "colocated_failure",
    "colocated_request_id",
];

/// The settings of a session that belong to it, by prefix.
pub const SETTINGS: &[&str] = &[
    keys::SESSION_CLEARED_NATIVE_PREFIX,
    keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
    keys::SESSION_PROVIDER_AUTH_RECOVERY_PREFIX,
    keys::SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX,
    keys::SESSION_MCP_BINDINGS_PREFIX,
];

/// One release of a Provider. The behaviour is only carried.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Option<String>,
    pub digest: Option<String>,
    pub behavior: Option<Value>,
}

impl Release {
    fn is(&self, target: Target<'_>) -> bool {
        self.version.as_deref() == Some(target.version)
            && self.digest.as_deref() == Some(target.digest)
    }

    fn same(&self, other: &Self) -> bool {
        self.version.is_some()
            && self.digest.is_some()
            && self.version == other.version
            && self.digest == other.digest
    }
}

/// Which release somebody expects.
#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    pub version: &'a str,
    pub digest: &'a str,
}

/// Values without a type here are kept as they are stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub agent_no: i64,
    pub release: Release,
    pub auth_generation: Option<i64>,
    pub execution: Option<Value>,
    pub cwd: String,
    /// Only of a conversation that has been used.
    pub native_id: Option<String>,
    pub colocated_failure: Option<Value>,
    pub colocated_request: Option<String>,
    /// The native IDs that a Clear discarded.
    pub cleared_natives: Option<Value>,
    pub reload_rollback: Option<Value>,
    pub auth_recovery: Option<Value>,
    pub update_when_idle: Option<Value>,
    pub mcp: Option<Value>,
}

/// Which login a change expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Login {
    /// The default account has no generation that counts.
    Default,
    Generation(Option<i64>),
}

#[derive(Clone, Debug)]
pub enum Change<'a> {
    /// Another release, with the record of the one before it. Without a record, the
    /// stored one stays.
    Reload {
        release: Release,
        login: Login,
        rollback: Option<Value>,
    },
    /// The worker of the earlier release is about to be stopped.
    StopAttempted {
        operation: &'a str,
        target: Target<'a>,
        rollback: Value,
    },
    /// Back to the release before `target`.
    Undo {
        release: Release,
        target: Target<'a>,
        login: Login,
    },
    Native(Option<String>),
    /// A Clear discards the conversation. `discarded` are the native IDs of all Clears
    /// that are still known.
    Clear {
        discarded: Value,
    },
}

impl Binding {
    /// What `change` makes of it. `None` if it expects something else, and then
    /// nothing changes.
    #[must_use]
    pub fn changed(&self, change: Change<'_>) -> Option<Self> {
        let logged_in = |login| match login {
            Login::Default => true,
            Login::Generation(expected) => self.auth_generation == expected,
        };
        let mut next = self.clone();
        match change {
            Change::Reload {
                release,
                login,
                rollback,
            } => {
                if !logged_in(login) {
                    return None;
                }
                next.release = release;
                next.reload_rollback = rollback.or(next.reload_rollback);
            }
            Change::StopAttempted {
                operation,
                target,
                rollback,
            } => {
                let stored = self.reload_rollback.as_ref()?;
                if !self.release.is(target) || !may_stop(stored, operation, target, &rollback) {
                    return None;
                }
                next.reload_rollback = Some(rollback);
            }
            Change::Undo {
                release,
                target,
                login,
            } => {
                // It may have been undone already.
                let known = self.release.is(target) || self.release.same(&release);
                if !known || !logged_in(login) {
                    return None;
                }
                next.release = release;
                next.reload_rollback = None;
            }
            Change::Native(id) => next.native_id = id,
            Change::Clear { discarded } => {
                next.native_id = None;
                next.cleared_natives = Some(discarded);
            }
        }
        Some(next)
    }

    /// Whether a Clear discarded this conversation.
    #[must_use]
    pub fn has_discarded(&self, native: &str) -> bool {
        let ids = self.cleared_natives.as_ref().and_then(Value::as_array);
        ids.is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(native)))
    }
}

/// Whether `next` may follow the stored record of a reload. Only one stop is ever
/// recorded for it, and that one may be recorded again.
#[must_use]
pub fn may_stop(stored: &Value, operation: &str, target: Target<'_>, next: &Value) -> bool {
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    if !stored.is_object()
        || text(stored, "target_version").as_deref() != Some(target.version)
        || text(stored, "target_digest").as_deref() != Some(target.digest)
    {
        return false;
    }
    let before = text(stored, "operation_id").unwrap_or_default();
    if !operation.is_empty() && !before.is_empty() && before != operation {
        return false;
    }
    let stop = text(next, "stop_command_id");
    match text(stored, "phase").as_deref() {
        None | Some("before_stop_attempt") => true,
        Some("stop_attempted") => stop.is_some() && text(stored, "stop_command_id") == stop,
        Some(_) => false,
    }
}

/// A binding as it is stored, with the number of the changes before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub revision: i64,
    pub binding: Binding,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Changed(Box<Stored>),
    /// The binding is another one than the caller read. Read it again and decide
    /// anew; nothing that was prepared from the earlier one may be written.
    Stale,
    /// The change expects something else of the binding.
    Refused,
}

impl Stored {
    fn next(&self, binding: Binding) -> Self {
        Self {
            revision: self.revision + 1,
            binding,
        }
    }

    /// An operation that was prepared when the binding had the revision `read`.
    #[must_use]
    pub fn operation(&self, read: i64, change: Change<'_>) -> Outcome {
        if self.revision != read {
            return Outcome::Stale;
        }
        self.binding
            .changed(change)
            .map_or(Outcome::Refused, |next| {
                Outcome::Changed(Box::new(self.next(next)))
            })
    }

    /// The conversation that the current worker reports. Nobody prepared this, so
    /// it expects no revision, but it is a change like any other: an operation
    /// that was prepared before it is stale. `None` if the ID is stored already.
    #[must_use]
    pub fn reported(&self, native: &str) -> Option<Self> {
        if self.binding.native_id.as_deref() == Some(native) {
            return None;
        }
        let change = Change::Native(Some(native.to_owned()));
        self.binding.changed(change).map(|next| self.next(next))
    }
}

/// Whether the binding of a session with this fork record may leave the main Store,
/// also at its creation. Until the fork has its conversation or never gets one, the
/// record and the native ID have to change together, and the record is there.
#[must_use]
pub fn fork_is_settled(record: Option<&Value>) -> bool {
    record.is_none_or(|record| {
        matches!(
            record.get("state").and_then(Value::as_str),
            Some("forked" | "discarded" | "refused")
        )
    })
}

#[cfg(test)]
mod tests;
