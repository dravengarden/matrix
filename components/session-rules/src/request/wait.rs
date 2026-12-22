//! The stored reason why an admitted prompt waits, and who may end the wait.

use serde_json::{Value, json};

use super::super::{Now, Status};

/// The wait of a prompt whose execution Machine is offline or booting. Only
/// the retry that found that Machine again sends the head.
pub const TARGET_REASON: &str = "the execution Machine is not ready";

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

/// Whether the wait names this head as a prompt that came back undelivered
/// from a crashed worker. Only that one may retry after a crash.
#[must_use]
pub fn returned_dispatch(wait: Option<&Value>, status: Status, head: Head<'_>) -> bool {
    let returned = wait.and_then(|wait| wait.get("retry_dispatch")?.as_str());
    status == Status::Crashed && returned.is_some() && head.cmid == returned
}

/// Whether nothing is left to wait for: the queue is empty, or a stopped
/// session abandoned an ordinary head.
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
                && !returned_dispatch(wait, status, head)
        })
}
