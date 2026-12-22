//! Which Claude failures hold a named account, and when that hold ends.
//!
//! Only two closed signals count. ACP's `authRequired` error, which our worker
//! rewrites to one fixed message, says Anthropic rejected the sign-in. The
//! `errorKind` field of a failed turn's error data carries Claude Code's own
//! error code. Text is never searched: an answer that merely mentions a code
//! must not stop every session of the account.
//!
//! Anything else holds nothing. That includes `rate_limit` (quota holds own
//! it), `authentication_failed` (left in `errorKind` only for a 403 that may
//! come from a firewall), and a disabled account that Claude Code reports as
//! `invalid_request`: it has no code of its own.

use super::{AccountState, Control};
use crate::provider_behavior::PROVIDER_AUTH_REQUIRED_PREFIX;

const LOGIN_REJECTED: &str = "login_rejected:";
/// The stored reason of a rejected sign-in nobody can name. No later sign-in
/// is known to replace it, so a person releases it.
pub const UNKNOWN_LOGIN: &str = "unknown_login_rejected";
/// The reason of the `ok` state after a newer sign-in ended a hold.
pub const SIGNED_IN_AGAIN: &str = "signed_in_again";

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

/// The stored reason of a rejected sign-in: `generation` on `machine`.
#[must_use]
pub fn login_reason(machine: &str, generation: u64) -> String {
    format!("{LOGIN_REJECTED}{generation}:{machine}")
}

/// The Machine and generation of the sign-in a hold waits to see replaced.
#[must_use]
pub fn rejected_login(control: &Control) -> Option<(&str, u64)> {
    (control.state == AccountState::VerificationRequired)
        .then(|| parse(&control.reason))
        .flatten()
}

fn parse(reason: &str) -> Option<(&str, u64)> {
    let (generation, machine) = reason.strip_prefix(LOGIN_REJECTED)?.split_once(':')?;
    Some((machine, generation.parse().ok()?))
}

/// Whether the hold in place stays as it is: a rejected sign-in never replaces
/// a hold only a person may end, and a repeated one changes nothing.
///
/// One Machine is recorded, because an account has one: the Controller admits
/// Claude on a single Machine (`RuntimeRestrictions`), for signing in as for
/// running. A rejection from another one changes nothing; should the pin have
/// moved in between, a person releases the hold.
#[must_use]
pub fn keeps(current: (AccountState, &str), next: (AccountState, &str)) -> bool {
    if current.0 != AccountState::VerificationRequired || next.0 != current.0 {
        return false;
    }
    let Some((machine, generation)) = parse(next.1) else {
        return false;
    };
    parse(current.1).is_none_or(|(held, since)| held != machine || since >= generation)
}

const LOGIN_WAIT: &str = "Claude rejected this account's sign-in; sign in to it again";
const UNKNOWN_LOGIN_WAIT: &str =
    "Claude rejected this account's sign-in; sign in to it again, then release it";
const ON_HOLD_WAIT: &str = "Anthropic put this account on hold; release it when that is resolved";

/// What a waiting session shows, when `reason` is one of these holds. A
/// requested verification keeps the account state's own text.
#[must_use]
pub fn describe(reason: &str) -> Option<&'static str> {
    if reason.starts_with(LOGIN_REJECTED) {
        return Some(LOGIN_WAIT);
    }
    match reason {
        UNKNOWN_LOGIN => Some(UNKNOWN_LOGIN_WAIT),
        "account_on_hold" => Some(ON_HOLD_WAIT),
        _ => None,
    }
}

/// The control revision that ended the account's last hold, and when. An owner
/// also clears other states this way; what follows is spaced the same.
#[must_use]
pub fn release(control: &Control) -> Option<(i64, i64)> {
    let released = control.state == AccountState::Ok
        && matches!(
            control.reason.as_str(),
            SIGNED_IN_AGAIN | "owner_clear" | "owner_unblock"
        );
    released.then_some((control.revision, control.updated_at_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(text: &str, data: &str) -> String {
        format!("error: Internal error: {text}: {data}")
    }

    #[test]
    fn only_closed_codes_hold_the_account() {
        let login = format!("{PROVIDER_AUTH_REQUIRED_PREFIX}Claude Code credentials expired");
        for ending in [
            format!("error: {login}: \"Authentication required\""),
            format!("acp connection: {login}"),
            failed("disabled", r#"{"errorKind":"oauth_org_not_allowed"}"#),
        ] {
            assert_eq!(classify(&ending), Some(ClaudeRefusal::Login), "{ending}");
        }
        // The recorded shape of 2026-11-11, with pretty-printed data.
        assert_eq!(
            classify(&failed(
                "API Error: Your account can't receive replies. Next step: https://example.test/",
                "{\n  \"errorKind\": \"verification_required\"\n}"
            )),
            Some(ClaudeRefusal::Person("verification_required"))
        );
        // A worker that failed while it started or restored its session.
        let ended = r#"Internal error: no replies: {"errorKind":"verification_required"}"#;
        for ending in [
            format!("acp connection: {ended}"),
            format!("worker sess-1 exited before readiness: acp connection: {ended}"),
            format!(
                "worker sess-1 entered Some(Crashed) before readiness: acp connection: {ended}"
            ),
            format!(
                "fallback after generation launch failed: worker sess-1 exited before readiness: \
                 acp connection: {ended}: worker sess-1 exited before readiness: acp connection: {ended}"
            ),
        ] {
            assert_eq!(
                classify(&ending),
                Some(ClaudeRefusal::Person("verification_required")),
                "{ending}"
            );
        }
        assert_eq!(
            classify(&format!(
                "worker sess-1 exited before readiness: acp connection: {login}"
            )),
            Some(ClaudeRefusal::Login)
        );
        assert_eq!(
            classify(&failed("held", r#"{"errorKind":"account_on_hold"}"#)),
            Some(ClaudeRefusal::Person("account_on_hold"))
        );
    }

    #[test]
    fn text_quota_and_unknown_failures_hold_nothing() {
        let quoted = r#"{"errorKind":"verification_required"}"#;
        for ending in [
            "EndTurn".to_owned(),
            "Refusal".to_owned(),
            "error: Please run /login".to_owned(),
            format!("error: the model said {PROVIDER_AUTH_REQUIRED_PREFIX}x"),
            format!("error: Internal error: {PROVIDER_AUTH_REQUIRED_PREFIX}x"),
            format!("error: {quoted}"),
            format!("the model quoted worker sess-1 exited before readiness: {quoted}"),
            failed(
                &format!("it printed: {quoted}"),
                r#"{"errorKind":"server_error"}"#,
            ),
            failed("limit", r#"{"errorKind":"rate_limit"}"#),
            failed("403", r#"{"errorKind":"authentication_failed"}"#),
            failed("disabled", r#"{"errorKind":"invalid_request"}"#),
            failed("new", r#"{"errorKind":"something_new"}"#),
            failed("verification_required", "{}"),
        ] {
            assert_eq!(classify(&ending), None, "{ending}");
        }
    }

    #[test]
    fn a_rejected_sign_in_never_replaces_a_persons_hold_or_repeats_itself() {
        let held = AccountState::VerificationRequired;
        let (old, new) = (login_reason("hawk", 4), login_reason("hawk", 5));
        let keeps = |current: &str, next: &str| keeps((held, current), (held, next));
        assert!(keeps("verification_required", &old) && keeps(UNKNOWN_LOGIN, &old));
        assert!(!keeps(&old, UNKNOWN_LOGIN) && parse(UNKNOWN_LOGIN).is_none());
        assert!(keeps(&old, &old) && keeps(&new, &old));
        assert!(!keeps(&old, &new));
        assert!(!keeps(&old, "verification_required"));
        assert!(!super::keeps((AccountState::Ok, ""), (held, &old)));
    }
}
