//! The stored reason why an admitted prompt waits, and who may end the wait.

use serde_json::{Value, json};

use super::super::{Now, Status};

/// The wait of a prompt whose execution Machine is offline or booting. Only
/// the retry that found that Machine again sends the head.
pub const TARGET_REASON: &str = "the execution Machine is not ready";

/// Why a prompt stays that the store could not record. It certainly did not leave, and
/// this does not end by itself: a person sends it.
pub const NOT_STORED: &str = "the message could not be recorded, so it was not sent; send it again";

/// The prompts of a stored wait that only a person sends, by message ID: those the store
/// could not record ([`NOT_STORED`]).
pub const FOR_PERSON_FIELD: &str = "for_person";

/// Whether `wait` tells a person to send such a prompt.
#[must_use]
pub fn is_not_stored(wait: Option<&Value>) -> bool {
    wait.and_then(|wait| wait.get("reason")?.as_str()) == Some(NOT_STORED)
}

/// The prompts that `wait` keeps for a person.
pub fn for_person(wait: Option<&Value>) -> impl Iterator<Item = &str> {
    let rows = wait.and_then(|wait| wait.get(FOR_PERSON_FIELD)?.as_array());
    rows.into_iter().flatten().filter_map(Value::as_str)
}

/// Set while another resource blocks a prompt that first waited for its
/// Machine: the displayed reason changes, the right to that retry does not.
pub const RETRY_FIELD: &str = "retry_target";

/// The stored wait that `reason` blocks next, after `current`: it keeps when
/// the wait began, the Machine retry, and the prompt that may retry.
#[must_use]
pub fn next_wait(current: Option<&Value>, reason: &str, now: Now) -> Value {
    let since = current
        .and_then(|wait| wait.get("since_ms").and_then(Value::as_i64))
        .unwrap_or_else(|| now.unix_ms());
    let mut wait = json!({"reason": reason, "since_ms": since});
    if let Some(cmid) = current.and_then(|wait| wait.get("retry_dispatch")) {
        wait["retry_dispatch"] = cmid.clone();
    }
    if reason == TARGET_REASON || current.is_some_and(awaits_target) {
        wait[RETRY_FIELD] = Value::Bool(true);
    }
    wait
}

/// Whether a stored wait keeps the right to the Machine retry.
#[must_use]
pub fn awaits_target(wait: &Value) -> bool {
    wait.get("reason").and_then(Value::as_str) == Some(TARGET_REASON)
        || wait.get(RETRY_FIELD).and_then(Value::as_bool) == Some(true)
}

/// The request a wait named before requests moved onto rows.
pub(super) struct Legacy {
    pub(super) command: Option<String>,
    row: Option<String>,
}

impl Legacy {
    pub(super) fn names(&self, row: &str) -> bool {
        self.row.as_deref().is_none_or(|named| named == row)
    }
}

pub(super) fn legacy(wait: Option<&Value>) -> Option<Legacy> {
    let wait = wait?;
    let field = |name| wait.get(name).and_then(Value::as_str).map(str::to_owned);
    (wait.get("explicit").and_then(Value::as_bool) == Some(true)).then(|| Legacy {
        command: field("cmid"),
        row: field("row"),
    })
}

/// Drop the binding that moved onto the rows.
#[must_use]
pub fn without_legacy(mut wait: Value) -> Value {
    if let Value::Object(wait) = &mut wait {
        for field in ["explicit", "row", "cmid"] {
            wait.remove(field);
        }
    }
    wait
}

/// The head of a session that waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head<'a> {
    pub cmid: Option<&'a str>,
    /// It is a request that had to wait.
    pub requested: bool,
}

/// Whether the wait names this head as a prompt that came back undelivered.
/// One that may have reached a worker is never named.
fn names(wait: Option<&Value>, head: Head<'_>) -> bool {
    let returned = wait.and_then(|wait| wait.get("retry_dispatch")?.as_str());
    returned.is_some() && head.cmid == returned
}

/// Whether the head may start a stopped session again without a person: it
/// came back undelivered, and the session crashed or a restart `cut_off` its
/// turn ([`super::super::restart::cut_off`]). A session that was stopped in
/// any other way waits for a person.
#[must_use]
pub fn returned_dispatch(
    wait: Option<&Value>,
    status: Status,
    cut_off: bool,
    head: Head<'_>,
) -> bool {
    let may = status == Status::Crashed || (status == Status::Interrupted && cut_off);
    may && names(wait, head)
}

/// Whether nothing is left to wait for: the queue is empty, or a stopped
/// session abandoned an ordinary head. A prompt that came back keeps its wait
/// even where it may not go by itself, so that a person sees it.
#[must_use]
pub fn retires(
    wait: Option<&Value>,
    status: Status,
    taken: bool,
    awaits_target: bool,
    head: Option<Head<'_>>,
) -> bool {
    !taken
        && head.is_none_or(|head| {
            matches!(status, Status::Crashed | Status::Interrupted)
                && !awaits_target
                && !head.requested
                && !names(wait, head)
        })
}
