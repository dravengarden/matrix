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
    let error = ending.strip_prefix("error: ").unwrap_or(ending);
    let projected = error.strip_prefix("acp connection: ").unwrap_or(error);
    if projected.starts_with(PROVIDER_AUTH_REQUIRED_PREFIX) {
        return Some(ClaudeRefusal::Login);
    }
    match error_kind(error)?.as_str() {
        "oauth_org_not_allowed" => Some(ClaudeRefusal::Login),
        "verification_required" => Some(ClaudeRefusal::Person("verification_required")),
        "account_on_hold" => Some(ClaudeRefusal::Person("account_on_hold")),
        _ => None,
    }
}

/// `errorKind` of the data that ends an ACP internal error. The data is the
/// one suffix that is a complete JSON object, so JSON quoted in the message
/// before it does not count.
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
const ON_HOLD_WAIT: &str = "Anthropic put this account on hold; release it when that is resolved";

/// What a waiting session shows, when `reason` is one of these holds. A
/// requested verification keeps the account state's own text.
#[must_use]
pub fn describe(reason: &str) -> Option<&'static str> {
    if reason.starts_with(LOGIN_REJECTED) {
        return Some(LOGIN_WAIT);
    }
    (reason == "account_on_hold").then_some(ON_HOLD_WAIT)
}

/// Whether a session's stored wait came from one of these holds.
#[must_use]
pub fn is_wait(wait: &str) -> bool {
    [
        LOGIN_WAIT,
        ON_HOLD_WAIT,
        AccountState::VerificationRequired.describe_for("claude-code"),
    ]
    .iter()
    .any(|text| wait.ends_with(text))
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
        assert!(keeps("verification_required", &old));
        assert!(keeps(&old, &old) && keeps(&new, &old));
        assert!(!keeps(&old, &new));
        assert!(!keeps(&old, "verification_required"));
        assert!(!super::keeps((AccountState::Ok, ""), (held, &old)));
    }
}
