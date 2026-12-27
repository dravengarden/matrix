//! Scope provider errors before account admission. See README for pinned sources.
//! The caller authenticates the worker, provider and account. Never use display
//! text as a signal name. No input strings escape the classifier.
use machine_wire::RuntimeEvent;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Decision {
    Conversation,
    Account {
        name: &'static str,
        stop_workers: bool,
    },
}
use Decision::{Account, Conversation};

const fn signal(name: &'static str) -> Decision {
    Account {
        name,
        stop_workers: false,
    }
}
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
    ("invalidPrompt", Conversation),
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
    ("antigravity-prompt-rejected", Conversation),
    ("antigravity-step-failed", Conversation),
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
    let rules = match provider {
        "codex" => CODEX,
        "antigravity" => ANTIGRAVITY,
        _ => return UNKNOWN,
    };
    rules
        .iter()
        .chain(COMMON)
        .find_map(|(code, result)| (*code == name).then_some(*result))
        .unwrap_or(UNKNOWN)
}

/// Protocol 81. Choose one report per failure at the join. Ordinary events,
/// including unknown event kinds, are not provider errors.
pub fn event(provider: &str, event: &RuntimeEvent) -> Option<Decision> {
    let raw = match event {
        RuntimeEvent::Error { message } => message.as_str(),
        RuntimeEvent::TurnEnded { stop_reason, .. } => stop_reason.strip_prefix("error: ")?,
        _ => return None,
    };
    Some(
        match provider {
            "codex" => codex(raw),
            "antigravity" => antigravity(raw),
            _ => None,
        }
        .unwrap_or(UNKNOWN),
    )
}

// Matrix 68e580ad7a, src/acp_session_conformance_tests.rs, and Codex v2.
fn codex(raw: &str) -> Option<Decision> {
    let data: Value =
        serde_json::from_str(raw.strip_prefix("Internal error: ").unwrap_or(raw)).ok()?;
    let name = match data.get("codexErrorInfo")? {
        Value::String(name) => name,
        Value::Object(tag) if tag.len() == 1 => tag.keys().next()?,
        _ => return None,
    };
    Some(classify("codex", name))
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
        return match classify("antigravity", code) {
            Conversation => None,
            hold => Some(hold),
        };
    }
    if evidence.contains_key("uncertain_effect") {
        return None;
    }
    let code = match header {
        "antigravity_prompt_rejected:image_answer"
            if class == "not_dispatched"
                && evidence.get("prompt_rejected")? == "image_answer"
                && ["dispatches", "successes", "transient"]
                    .iter()
                    .all(|key| backend[*key] == 0)
                && backend.get("refusals")?.as_array()?.is_empty() =>
        {
            "image_answer"
        }
        "antigravity_turn_error"
            if class == "ok" && data["errorKind"] == "provider_model_not_found" =>
        {
            "provider_model_not_found"
        }
        _ if class == "ok" && data["errorKind"] == "provider_step_failed" => {
            let step = evidence.get("antigravity_step_failure")?;
            let code = header.strip_prefix("antigravity_step_failed:")?;
            match (
                code,
                step.get("status")?.as_str()?,
                step.get("code")?.as_u64()?,
            ) {
                ("not_found_404", "NOT_FOUND", 404)
                | ("invalid_argument_400", "INVALID_ARGUMENT", 400) => code,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(classify("antigravity", code))
}

#[cfg(test)]
mod tests;
