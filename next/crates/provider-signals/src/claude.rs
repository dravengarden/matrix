//! ACP error framing adapted from components/store/src/account_controls/claude_refusal.rs
//! at 68e580ad7ad79c634f211474a3e522253b27a265. Only trusted error channels
//! enter this parser. A failed parse requires a person, even for overload.
use super::{Decision, UNKNOWN, signal};
use machine_wire::{RuntimeEvent, WorkerState};

pub const LOGIN: &str = "login_rejected";

pub fn matches(provider: &str) -> bool {
    matches!(
        provider.to_ascii_lowercase().as_str(),
        "claude"
            | "claude-code"
            | "claude-code.anthropic"
            | "claude-code.anthropic.subscription"
            | "matrix-pi.anthropic"
            | "claude-deepseek"
            | "matrix-pi-anthropic"
            | "anthropic"
    )
}

pub(super) fn code(kind: &str) -> Decision {
    match kind {
        "oauth_org_not_allowed" => signal(LOGIN),
        "verification_required" => signal("verification_required"),
        "account_on_hold" => signal("account_on_hold"),
        "authentication_failed" => signal("authentication_failed"),
        "invalid_request" => signal("invalid_request"),
        "rate_limit" => signal("rate_limit"),
        _ => UNKNOWN,
    }
}

pub(super) fn event(event: &RuntimeEvent) -> Option<Decision> {
    match event {
        RuntimeEvent::Error { message } => Some(failure(Some(message))),
        RuntimeEvent::Status { state, detail } => status(state, detail.as_deref()),
        RuntimeEvent::TurnEnded { stop_reason, .. } => match stop_reason.as_str() {
            "Refusal" | "refusal" => Some(Decision::HoldSession),
            "EndTurn" | "end_turn" | "MaxTokens" | "max_tokens" | "MaxTurnRequests"
            | "max_turn_requests" | "Cancelled" | "cancelled" => None,
            reason if reason.starts_with("error: ") => Some(failure(Some(reason))),
            _ => Some(UNKNOWN),
        },
        _ => None,
    }
}

/// A normal exit (including hibernation) has no failure channel.
pub fn status(state: &WorkerState, detail: Option<&str>) -> Option<Decision> {
    match (state, detail) {
        // The ACP worker latches this exact marker when recycling a refusal.
        (WorkerState::Crashed, Some("model refusal")) => Some(Decision::HoldSession),
        (WorkerState::Crashed, _) => Some(failure(detail)),
        _ => None,
    }
}

/// Only for a refused start, crashed worker or error event. No display text.
pub fn failure(detail: Option<&str>) -> Decision {
    let error = unwrapped(detail.unwrap_or_default());
    if error.starts_with("Provider authentication required - ") {
        return signal(LOGIN);
    }
    // Only the final, complete data object counts. Quoted objects earlier
    // in the diagnostic are not evidence of the error kind.
    if let Some(mut rest) = error.strip_prefix("Internal error: ") {
        loop {
            if rest.starts_with('{')
                && let Ok(data) = serde_json::from_str::<serde_json::Value>(rest)
            {
                return data
                    .get("errorKind")
                    .and_then(|v| v.as_str())
                    .map_or(UNKNOWN, code);
            }
            let Some((_, suffix)) = rest.split_once(": ") else {
                break;
            };
            rest = suffix;
        }
    }
    UNKNOWN
}

pub(super) fn unwrapped(ending: &str) -> &str {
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
