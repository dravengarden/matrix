//! Which Claude failures say that Anthropic refused the account.
//!
//! Only two closed signals count. ACP's `authRequired` error, which our worker
//! rewrites to one fixed message, says Anthropic rejected the sign-in. The
//! `errorKind` field of a failed turn's error data carries Claude Code's own
//! error code. Text is never searched: an answer that merely mentions a code
//! must not stop every session of the account.
//!
//! Anything else is no refusal. That includes `rate_limit` (quota holds own
//! it), `authentication_failed` (left in `errorKind` only for a 403 that may
//! come from a firewall), and a disabled account that Claude Code reports as
//! `invalid_request`: it has no code of its own.
//!
//! The Machine compiles this file too (`components/machine/src/lib.rs`), so it
//! uses nothing of the account controls.

use crate::provider_behavior::PROVIDER_AUTH_REQUIRED_PREFIX;

/// Why Claude refused the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaudeRefusal {
    /// The sign-in was rejected. Ends with the next completed sign-in.
    Login,
    /// Anthropic wants something from the account's holder. Ends when a
    /// person releases it.
    Person(&'static str),
}

/// Classify a turn ending (`error: ...`) or a worker's crash detail.
#[must_use]
pub fn classify(ending: &str) -> Option<ClaudeRefusal> {
    let error = unwrapped(ending);
    if error.starts_with(PROVIDER_AUTH_REQUIRED_PREFIX) {
        return Some(ClaudeRefusal::Login);
    }
    match error_kind(error)?.as_str() {
        "oauth_org_not_allowed" => Some(ClaudeRefusal::Login),
        "verification_required" => Some(ClaudeRefusal::Person("verification_required")),
        "account_on_hold" => Some(ClaudeRefusal::Person("account_on_hold")),
        _ => None,
    }
}

/// The ACP error inside what the worker and the Machine say around it: a turn
/// (`error: `), a connection, and a worker that never became ready.
fn unwrapped(ending: &str) -> &str {
    let mut error = ending.strip_prefix("error: ").unwrap_or(ending);
    error = error
        .strip_prefix("fallback after generation launch failed: ")
        .unwrap_or(error);
    if let Some((worker, detail)) = error.split_once(" before readiness: ")
        && let Some(worker) = worker.strip_prefix("worker ")
        && let Some((_, end)) = worker.split_once(' ')
        && matches!(
            end,
            "exited" | "entered Some(Crashed)" | "entered Some(Exited)"
        )
    {
        error = detail;
    }
    error.strip_prefix("acp connection: ").unwrap_or(error)
}

/// `errorKind` of the data that ends an ACP internal error. The data is the
/// one suffix that is a complete JSON object, so JSON quoted in the message
/// before it does not count.
///
/// An error without data whose message itself ends in such JSON cannot be told
/// apart here. It holds the account although Anthropic refused nothing. That
/// is the safe direction: a person releases it, and nothing was sent.
fn error_kind(error: &str) -> Option<String> {
    let mut rest = error.strip_prefix("Internal error")?;
    while let Some((_, suffix)) = rest.split_once(": ") {
        if suffix.starts_with('{')
            && let Ok(data) = serde_json::from_str::<serde_json::Value>(suffix)
        {
            return data.get("errorKind")?.as_str().map(str::to_owned);
        }
        rest = suffix;
    }
    None
}
