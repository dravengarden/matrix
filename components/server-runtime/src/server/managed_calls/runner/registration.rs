//! Policy reservation and failure handling for managed child registration.
use super::{AppState, RETRY, Record};

pub(super) async fn reserve_child(
    state: &AppState,
    record: &Record,
    registration: &crate::core::SessionRegistration,
) -> Result<(), &'static str> {
    let mut selected = crate::server::agents::calls::active();
    if selected.is_none()
        && let Some(preset) = record.preset.as_deref()
    {
        selected = Some(
            Box::pin(super::super::implicit::binding(
                state,
                registration
                    .owner_user_id
                    .as_deref()
                    .ok_or("account_owner_required")?,
                &record.provider,
                registration.provider_account_id.as_str(),
                preset,
                (
                    &registration.provider_version,
                    &registration.provider_generation_digest,
                ),
                record.purpose.is_review(),
            ))
            .await?,
        );
    }
    crate::server::agents::policy::reserve(
        state,
        registration,
        selected.as_ref(),
        record.preset.as_deref(),
        Some((&record.placement.parent_session_id, false)),
        crate::server::agents::CallerKind::AgentInitiated,
        None,
    )
    .await
    .map_err(|reason| crate::server::agents::policy::child_refusal(&reason))
}

pub(super) fn classify_registration_error(error: &str, is_default_account: bool) -> &'static str {
    let message = error.to_ascii_lowercase();
    let contains_any = |patterns: &[&str]| patterns.iter().any(|pattern| message.contains(pattern));
    if contains_any(&[
        "machine_unavailable",
        "machine_connection_changed",
        "provider is changing",
        "database is locked",
        "sqlite_busy",
    ]) {
        RETRY
    } else if contains_any(&[
        "placement refused",
        "policy",
        "registration intent",
        "runtime_not_allowed",
        "invalid_local_registration",
    ]) {
        "policy_refused"
    } else if is_default_account {
        "provider_unavailable"
    } else {
        "authentication_required"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_errors_distinguish_policy_contention_and_login() {
        for default in [true, false] {
            for error in [
                "placement refused",
                "policy denied",
                "missing registration intent",
                "runtime_not_allowed",
                "invalid_local_registration",
            ] {
                assert_eq!(
                    classify_registration_error(error, default),
                    "policy_refused"
                );
            }
            for error in [
                "machine_unavailable",
                "machine_connection_changed",
                "Provider is changing...",
                "database is locked",
                "policy: SQLITE_BUSY_SNAPSHOT",
            ] {
                assert_eq!(classify_registration_error(error, default), RETRY);
            }
        }
        assert_eq!(
            classify_registration_error("native_login_required", false),
            "authentication_required"
        );
        assert_eq!(
            classify_registration_error("native_login_required", true),
            "provider_unavailable"
        );
    }
}
