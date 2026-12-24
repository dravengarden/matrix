//! How a refusal by Claude holds a named account, and when that hold ends.
//! `claude_refusal` says what counts as one; anything else holds nothing.

pub use super::claude_refusal::{ClaudeRefusal, classify};
use super::{AccountState, Control};

const LOGIN_REJECTED: &str = "login_rejected:";
/// The stored reason of a rejected sign-in nobody can name. No later sign-in
/// is known to replace it, so a person releases it.
pub const UNKNOWN_LOGIN: &str = "unknown_login_rejected";
/// The stored reason of an account held because a database was restored from a
/// backup, which may lack a newer hold. Only a person releases it.
pub const RESTORED: &str = "restored_from_backup";
/// The reason of the `ok` state after a newer sign-in ended a hold.
pub const SIGNED_IN_AGAIN: &str = "signed_in_again";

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
///
/// A restore replaces only a hold that a newer sign-in would end.
#[must_use]
pub fn keeps(current: (AccountState, &str), next: (AccountState, &str)) -> bool {
    if current.0 != AccountState::VerificationRequired || next.0 != current.0 {
        return false;
    }
    if next.1 == RESTORED {
        return parse(current.1).is_none();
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
const RESTORED_WAIT: &str =
    "Matrix was restored from a backup; check this Claude account, then release it";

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
        RESTORED => Some(RESTORED_WAIT),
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
    use crate::provider_behavior::PROVIDER_AUTH_REQUIRED_PREFIX;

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
        let (old, new) = (login_reason("mach-a", 4), login_reason("mach-a", 5));
        let keeps = |current: &str, next: &str| keeps((held, current), (held, next));
        assert!(keeps("verification_required", &old) && keeps(UNKNOWN_LOGIN, &old));
        assert!(!keeps(&old, UNKNOWN_LOGIN) && parse(UNKNOWN_LOGIN).is_none());
        assert!(keeps(&old, &old) && keeps(&new, &old));
        assert!(!keeps(&old, &new));
        assert!(!keeps(&old, "verification_required"));
        assert!(!super::keeps((AccountState::Ok, ""), (held, &old)));
    }

    #[test]
    fn a_restore_replaces_only_what_a_sign_in_would_end() {
        let held = AccountState::VerificationRequired;
        let login = login_reason("mach-a", 4);
        let keeps = |current: &str, next: &str| keeps((held, current), (held, next));
        assert!(!keeps(&login, RESTORED) && keeps(RESTORED, &login));
        for person in ["verification_required", "account_on_hold", UNKNOWN_LOGIN] {
            assert!(keeps(person, RESTORED), "{person}");
        }
        assert!(keeps(RESTORED, RESTORED) && parse(RESTORED).is_none());
        assert!(!super::keeps((AccountState::Ok, ""), (held, RESTORED)));
    }
}
