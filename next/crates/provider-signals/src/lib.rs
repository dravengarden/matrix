//! Scope provider errors before account admission. See README for pinned sources.
//! The caller authenticates the worker, provider and account. Never use display
//! text as a signal name. No input strings escape the classifier.
pub mod claude;
mod pi;
use machine_wire::RuntimeEvent;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Decision {
    Conversation,
    /// The model refused this answer, or the worker outlives a failure that
    /// proves nothing about the account. Pause this session before dispatch.
    HoldSession,
    Account {
        name: &'static str,
        stop_workers: bool,
    },
}
use Decision::{Account, Conversation, HoldSession};

const fn signal(name: &'static str) -> Decision {
    Account {
        name,
        stop_workers: false,
    }
}
const OVERLOAD: Decision = signal("serverOverloaded");
const UNKNOWN: Decision = signal("unknown_refusal");
const SUSPENSION: Decision = Account {
    name: "suspended",
    stop_workers: true,
};
const VIOLATION: Decision = Account {
    name: "policy_violation",
    stop_workers: true,
};

type Rule = (&'static str, Decision);
// Matrix's normalized tool/sandbox errors and account classifications.
const COMMON: &[Rule] = &[
    ("badRequest", Conversation),
    ("toolError", Conversation),
    ("toolFailure", Conversation),
    ("sandboxError", Conversation),
    ("sandboxFailure", Conversation),
    ("suspended", SUSPENSION),
    ("suspension", SUSPENSION),
    ("policy_violation", VIOLATION),
];
// CodexErrorInfo. Unlisted service errors stay on the person-review path.
// A spend cap is not a timed token limit. A route restriction is not a violation.
const CODEX: &[Rule] = &[
    ("contextWindowExceeded", Conversation),
    ("sessionBudgetExceeded", Conversation),
    ("threadRollbackFailed", Conversation),
    ("activeTurnNotSteerable", Conversation),
    ("httpConnectionFailed", OVERLOAD),
    ("responseStreamConnectionFailed", OVERLOAD),
    ("responseStreamDisconnected", OVERLOAD),
    ("responseTooManyFailedAttempts", OVERLOAD),
    ("internalServerError", OVERLOAD),
    ("invalidPrompt", UNKNOWN),
    ("unauthorized", UNKNOWN),
    ("rateLimitExceeded", UNKNOWN),
    ("apiKeySpendLimitExceeded", UNKNOWN),
    ("projectSpendLimitExceeded", UNKNOWN),
    ("organizationSpendLimitExceeded", UNKNOWN),
    ("gatewaySpendLimitExceeded", UNKNOWN),
    ("cyberPolicy", UNKNOWN),
    ("bioPolicy", UNKNOWN),
    ("inferenceHookDenied", UNKNOWN),
    ("policyCapacityUnavailable", UNKNOWN),
    ("tooManyDenials", UNKNOWN),
    ("usageLimitExceeded", signal("usageLimitExceeded")),
    ("serverOverloaded", signal("serverOverloaded")),
    ("provider-overloaded", signal("serverOverloaded")),
    ("flexUnavailable", signal("serverOverloaded")),
    ("misalignmentPolicyViolation", VIOLATION),
];
// Matrix Antigravity proxy and its recorded step failures.
const ANTIGRAVITY: &[Rule] = &[
    ("location_unsupported", signal("location_unsupported")),
    ("verification_required", signal("verification_required")),
    ("rate_limited", signal("rate_limited")),
    ("image_answer", Conversation),
    ("provider_model_not_found", Conversation),
    ("invalid_argument_400", Conversation),
    ("not_found_404", Conversation),
    // Classification names in plugins/antigravity/provider.json at 68e580ad7a.
    ("serverOverloaded", OVERLOAD),
    ("unknown_refusal", UNKNOWN),
    ("provider_auth_failed", UNKNOWN),
    (
        "antigravity-verification-required",
        signal("verification_required"),
    ),
    (
        "antigravity-location-unsupported",
        signal("location_unsupported"),
    ),
    ("antigravity-rate-limited", signal("rate_limited")),
    ("antigravity-suspended", SUSPENSION),
    ("antigravity-policy-violation", VIOLATION),
    ("antigravity-unknown-refusal", UNKNOWN),
];

/// For an already authenticated, structured error code, never prose.
pub fn classify(provider: &str, name: &str) -> Decision {
    if claude::matches(provider) {
        return claude::code(name);
    }
    known(provider, name).unwrap_or(UNKNOWN)
}

fn known(provider: &str, name: &str) -> Option<Decision> {
    let rules = match provider {
        "codex" => CODEX,
        "antigravity" => ANTIGRAVITY,
        _ => return None,
    };
    rules
        .iter()
        .chain(COMMON)
        .find_map(|(code, result)| (*code == name).then_some(*result))
}

/// A rejected start or crash carries a diagnostic, sometimes inside
/// Machine readiness framing. Only Claude treats every failure as a hold.
pub fn failure(provider: &str, detail: Option<&str>) -> Option<Decision> {
    if matches!(provider, "codex-deepseek" | "deepseek-harness" | "grok") {
        return Some(UNKNOWN);
    }
    if pi::matches(provider) {
        return Some(UNKNOWN);
    }
    if claude::matches(provider) {
        return Some(claude::failure(detail));
    }
    let raw = claude::unwrapped(detail?);
    diagnostic(provider, raw).filter(|d| matches!(d, Account { .. }))
}

fn diagnostic(provider: &str, raw: &str) -> Option<Decision> {
    match provider {
        "codex" => codex(raw),
        "antigravity" => antigravity(raw),
        _ => None,
    }
}

/// Protocol 81. The join must select one report per failure. A bare Error
/// can be a session diagnostic for Codex or Antigravity. Claude requires
/// review even for an unknown bare error.
/// As in account_controls::signal_transition, an unclassified runtime
/// failure does not by itself establish an account refusal.
pub fn event(provider: &str, event: &RuntimeEvent) -> Option<Decision> {
    if pi::matches(provider) {
        return pi::event(event);
    }
    if claude::matches(provider) {
        return claude::event(event);
    }
    let (raw, ending) = match event {
        RuntimeEvent::Status {
            state: machine_wire::WorkerState::Crashed,
            detail,
        } => return failure(provider, detail.as_deref()),
        RuntimeEvent::Error { message } => (message.as_str(), false),
        RuntimeEvent::TurnEnded { stop_reason, .. } => (stop_reason.strip_prefix("error: ")?, true),
        _ => return None,
    };
    if matches!(provider, "codex-deepseek" | "deepseek-harness" | "grok") {
        return Some(UNKNOWN);
    }
    if raw.starts_with("prompt blocked: ") {
        return ending.then_some(Conversation);
    }
    let parsed = diagnostic(provider, raw);
    if ending {
        Some(parsed.unwrap_or_else(|| match provider {
            // Malformed refusal envelopes still require review. Never turn
            // conflicting structured evidence into an ordinary session error.
            "antigravity" if !raw.starts_with("antigravity_") => Conversation,
            "codex" if !raw.contains("codexErrorInfo") && !raw.contains("httpStatusCode") => {
                Conversation
            }
            _ => UNKNOWN,
        }))
    } else {
        parsed.filter(|d| matches!(d, Account { .. }))
    }
}

/// The provider refused the credential that one worker works with. Where the
/// service keeps the newest credential of an account, this says nothing about
/// the account: another Machine can have used up the older one.
pub fn credential_refused(provider: &str, event: &RuntimeEvent) -> bool {
    match event {
        RuntimeEvent::Status {
            state: machine_wire::WorkerState::Crashed,
            detail,
        } => credential_failure(provider, detail.as_deref()),
        RuntimeEvent::Error { message } => provider == "codex" && unauthorized(message),
        RuntimeEvent::TurnEnded { stop_reason, .. } => {
            provider == "codex"
                && stop_reason
                    .strip_prefix("error: ")
                    .is_some_and(unauthorized)
        }
        _ => false,
    }
}

/// The same for a rejected start or a crash.
pub fn credential_failure(provider: &str, detail: Option<&str>) -> bool {
    provider == "codex" && detail.is_some_and(|raw| unauthorized(claude::unwrapped(raw)))
}

fn unauthorized(raw: &str) -> bool {
    // Only what the rules below already took for a refusal of the account.
    codex(raw) == Some(UNKNOWN)
        && serde_json::from_str::<Value>(raw.strip_prefix("Internal error: ").unwrap_or(raw))
            .is_ok_and(|data| {
                let info = &data["codexErrorInfo"];
                let nested = info.as_object().and_then(|tag| tag.values().next());
                info == "unauthorized"
                    || info.get("unauthorized").is_some()
                    || data["httpStatusCode"] == 401
                    || nested.is_some_and(|detail| detail["httpStatusCode"] == 401)
            })
}

// Matrix 68e580ad7a, src/acp_session_conformance_tests.rs, and Codex v2.
fn codex(raw: &str) -> Option<Decision> {
    let data: Value =
        serde_json::from_str(raw.strip_prefix("Internal error: ").unwrap_or(raw)).ok()?;
    let (name, nested) = match data.get("codexErrorInfo")? {
        Value::String(name) => (name, None),
        Value::Object(tag) if tag.len() == 1 => {
            let (name, detail) = tag.iter().next()?;
            (name, detail.as_object()?.get("httpStatusCode"))
        }
        _ => return None,
    };
    let decision = known("codex", name).or_else(|| {
        (nested.is_none() && data.get("httpStatusCode").is_none()).then_some(Conversation)
    })?;
    // A nested null must never mask an explicit refusal on the envelope.
    for status in [nested, data.get("httpStatusCode")].into_iter().flatten() {
        if status.is_null() {
            continue;
        }
        if matches!(status.as_u64(), Some(401 | 403 | 429))
            && !matches!(decision, SUSPENSION | VIOLATION)
            || (decision == OVERLOAD && !matches!(status.as_u64(), Some(500..=599)))
        {
            return Some(UNKNOWN);
        }
    }
    Some(decision)
}

// Adapted from Matrix 68e580ad7a, components/store/src/account_controls.rs.
// Require a matching code in the proxy envelope and its structured evidence.
fn antigravity(raw: &str) -> Option<Decision> {
    let (header, json) = raw.split_once(": ")?;
    let data: Value = serde_json::from_str(json).ok()?;
    let evidence = data.get("cowboy")?.as_object()?;
    if let Some(tool) = header.strip_prefix("antigravity_policy_violation:") {
        return (!tool.is_empty()
            && tool.len() <= 128
            && tool
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            && evidence.get("policy_violation")?.as_str()? == tool)
            .then_some(VIOLATION);
    }
    if evidence.contains_key("policy_violation") {
        return None;
    }
    let backend = evidence.get("antigravity_backend")?;
    let class = backend.get("class")?.as_str()?;
    if let Some(code) = header.strip_prefix("antigravity_backend_refusal:") {
        if class != code {
            return None;
        }
        // A new backend refusal class cannot borrow a local step name.
        return match code {
            // This proxy class carries no trusted reset time.
            "rate_limited" | "verification_required" | "location_unsupported" | "suspended" => {
                known("antigravity", code)
            }
            // Its worker lives on, so nothing else would stop the queue.
            "unknown_refusal" => Some(HoldSession),
            _ => None,
        };
    }
    // As in signal_transition: neither an uncertain effect nor missing proof
    // says anything about the account. Listed refusals and other classes do.
    let unproven = matches!(class, "ok" | "unknown_refusal")
        && backend
            .get("refusals")
            .is_none_or(|r| r.as_array().is_some_and(Vec::is_empty));
    let code = match header {
        "antigravity_prompt_rejected:image_answer"
            if class == "not_dispatched"
                && !evidence.contains_key("uncertain_effect")
                && evidence.get("prompt_rejected")? == "image_answer"
                && ["dispatches", "successes", "transient"]
                    .iter()
                    .all(|key| backend[*key] == 0)
                && backend.get("refusals")?.as_array()?.is_empty() =>
        {
            "image_answer"
        }
        "antigravity_turn_error" if unproven => {
            return match data.get("errorKind") {
                None if !evidence.contains_key("antigravity_step_failure") => Some(Conversation),
                Some(kind) if kind == "provider_auth_failed" => Some(UNKNOWN),
                Some(kind) if kind == "provider_model_not_found" => Some(Conversation),
                _ => None,
            };
        }
        _ if class == "ok" && unproven && data["errorKind"] == "provider_step_failed" => {
            return step(
                header.strip_prefix("antigravity_step_failed:")?,
                evidence.get("antigravity_step_failure")?,
            );
        }
        _ => return None,
    };
    known("antigravity", code)
}

// Match stepFailureCode in antigravity-acp/evidence.mjs at 68e580ad7a.
// Never infer a connection failure from a missing or malformed step alone.
fn step(name: &str, step: &Value) -> Option<Decision> {
    let status = match &step["status"] {
        Value::Null => None,
        Value::String(s)
            if (2..=64).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') =>
        {
            Some(s.as_str())
        }
        _ => return None,
    };
    let code = match &step["code"] {
        Value::Null => None,
        number => Some(number.as_u64()?),
    };
    let expected = match (status, code) {
        (Some(s), Some(c)) => format!("{}_{c}", s.to_ascii_lowercase()),
        (Some(s), None) => s.to_ascii_lowercase(),
        (None, Some(c)) => format!("http_{c}"),
        _ => return None,
    };
    if name != expected {
        return None;
    }
    match (status, code) {
        (Some("NOT_FOUND"), Some(404)) | (Some("INVALID_ARGUMENT"), Some(400)) => {
            known("antigravity", name)
        }
        (Some("UNAVAILABLE" | "INTERNAL" | "DEADLINE_EXCEEDED"), None | Some(500..=599))
        | (None, Some(500..=599)) => Some(OVERLOAD),
        // Google refused access or quota without a reason the proxy knows.
        (Some("UNAUTHENTICATED" | "PERMISSION_DENIED" | "RESOURCE_EXHAUSTED"), _)
        | (_, Some(401 | 403 | 429)) => Some(UNKNOWN),
        _ => Some(HoldSession),
    }
}

#[cfg(test)]
mod tests;
