use super::{
    Decision::{self, Account, Conversation},
    classify, event,
};
use machine_wire::RuntimeEvent;
use serde_json::json;

fn account(name: &'static str) -> Decision {
    Account {
        name,
        stop_workers: matches!(name, "suspended" | "policy_violation"),
    }
}
fn error(provider: &str, message: &str) -> Decision {
    let end = RuntimeEvent::TurnEnded {
        turn_id: "turn".into(),
        stop_reason: format!("error: {message}"),
        usage: None,
    };
    event(provider, &end).expect("error ending")
}

#[test]
fn codex_names() {
    for name in [
        "contextWindowExceeded",
        "sessionBudgetExceeded",
        "badRequest",
        "threadRollbackFailed",
        "activeTurnNotSteerable",
        "sandboxError",
        "sandboxFailure",
        "toolError",
        "toolFailure",
    ] {
        assert_eq!(classify("codex", name), Conversation, "{name}");
    }
    for name in [
        "invalidPrompt",
        "apiKeySpendLimitExceeded",
        "projectSpendLimitExceeded",
        "organizationSpendLimitExceeded",
        "gatewaySpendLimitExceeded",
        "rateLimitExceeded",
        "modelNotFound",
        "policyCapacityUnavailable",
        "inferenceHookDenied",
        "cyberPolicy",
        "bioPolicy",
        "tooManyDenials",
        "unauthorized",
        "other",
    ] {
        assert_eq!(
            classify("codex", name),
            account("unknown_refusal"),
            "{name}"
        );
    }
    for name in ["serverOverloaded", "usageLimitExceeded"] {
        assert_eq!(classify("codex", name), account(name));
    }
    assert_eq!(
        classify("codex", "flexUnavailable"),
        account("serverOverloaded")
    );
    assert_eq!(
        classify("codex", "misalignmentPolicyViolation"),
        account("policy_violation")
    );
}
#[test]
fn context_window_exceeded_stays_local_even_when_the_message_mentions_an_account() {
    let raw = r#"Internal error: {"message":"suspended","codexErrorInfo":"contextWindowExceeded"}"#;
    assert_eq!(error("codex", raw), Conversation);
    assert_eq!(
        error(
            "codex",
            r#"{"codexErrorInfo":{"activeTurnNotSteerable":{"turnKind":"review"}}}"#
        ),
        Conversation
    );
    assert_eq!(
        error("codex", r#"{"codexErrorInfo":"serverOverloaded"}"#),
        account("serverOverloaded")
    );
}
#[test]
fn antigravity_names() {
    for name in [
        "verification_required",
        "location_unsupported",
        "suspended",
        "policy_violation",
        "unknown_refusal",
    ] {
        assert_eq!(classify("antigravity", name), account(name));
    }
    for name in [
        "image_answer",
        "not_found_404",
        "invalid_argument_400",
        "provider_model_not_found",
        "toolError",
        "toolFailure",
        "sandboxError",
        "sandboxFailure",
        "badRequest",
    ] {
        assert_eq!(classify("antigravity", name), Conversation, "{name}");
    }
    assert_eq!(
        classify("antigravity", "provider_auth_failed"),
        account("unknown_refusal")
    );
}
#[test]
fn proxy_refusals_and_executed_tools() {
    for class in [
        "verification_required",
        "location_unsupported",
        "rate_limited",
        "suspended",
        "unknown_refusal",
    ] {
        let data = json!({"cowboy":{"antigravity_backend":{"class":class}}});
        assert_eq!(
            error(
                "antigravity",
                &format!("antigravity_backend_refusal:{class}: {data}")
            ),
            account(if class == "rate_limited" {
                "unknown_refusal"
            } else {
                class
            })
        );
    }
    assert_eq!(
        error(
            "antigravity",
            r#"antigravity_policy_violation:read_file: {"cowboy":{"policy_violation":"read_file"}}"#
        ),
        account("policy_violation")
    );
}
#[test]
fn only_proven_local_proxy_errors_are_exempt() {
    for (name, status, code) in [
        ("not_found_404", "NOT_FOUND", 404),
        ("invalid_argument_400", "INVALID_ARGUMENT", 400),
    ] {
        let data = json!({"errorKind":"provider_step_failed","cowboy":{"antigravity_backend":{"class":"ok"},"antigravity_step_failure":{"status":status,"code":code}}});
        assert_eq!(
            error(
                "antigravity",
                &format!("antigravity_step_failed:{name}: {data}")
            ),
            Conversation
        );
    }
    let data = json!({"cowboy":{"prompt_rejected":"image_answer","antigravity_backend":{"class":"not_dispatched","dispatches":0,"transient":0,"successes":0,"refusals":[]}}});
    assert_eq!(
        error(
            "antigravity",
            &format!("antigravity_prompt_rejected:image_answer: {data}")
        ),
        Conversation
    );
}
#[test]
fn unknown_names_and_untrusted_prose_never_leave_the_classifier() {
    for provider in ["codex", "antigravity", "other"] {
        for name in [
            "",
            "newName",
            "badRequestExtra",
            "private message: suspended",
            "contextWindowExceeded ",
            "ContextWindowExceeded",
        ] {
            assert_eq!(classify(provider, name), account("unknown_refusal"));
        }
        for message in [
            "private message: contextWindowExceeded",
            "antigravity_backend_refusal:suspended",
            r#"antigravity_policy_violation:a: {"cowboy":{"policy_violation":"b"}}"#,
            r#"{"message":"badRequest"}"#,
            r#"{"codexErrorInfo":{"badRequest":{},"other":{}}}"#,
        ] {
            assert_eq!(error(provider, message), account("unknown_refusal"));
        }
    }
    assert_eq!(
        classify("codex", "image_answer"),
        account("unknown_refusal")
    );
    assert_eq!(
        classify("antigravity", "usageLimitExceeded"),
        account("unknown_refusal")
    );
}
#[test]
fn other_events_do_not_reach_the_authority() {
    for frame in [
        RuntimeEvent::TurnEnded {
            turn_id: "t".into(),
            stop_reason: "EndTurn".into(),
            usage: None,
        },
        RuntimeEvent::Update {
            update: json!({"message":"suspended"}),
            cmid: None,
        },
        RuntimeEvent::Unknown {
            kind: "future".into(),
            raw: "private".into(),
        },
    ] {
        assert_eq!(event("codex", &frame), None);
    }
}
#[test]
fn inconsistent_or_new_backend_errors_are_account_signals() {
    for message in [
        r#"antigravity_backend_refusal:image_answer: {"cowboy":{"antigravity_backend":{"class":"image_answer"}}}"#,
        r#"antigravity_backend_refusal:suspended: {"cowboy":{"antigravity_backend":{"class":"rate_limited"}}}"#,
        r#"antigravity_step_failed:invalid_argument_400: {"errorKind":"provider_step_failed","cowboy":{"antigravity_backend":{"class":"ok"},"antigravity_step_failure":{"status":"UNAUTHENTICATED","code":401}}}"#,
        r#"antigravity_turn_error: {"errorKind":"provider_auth_failed","cowboy":{"antigravity_backend":{"class":"ok"}}}"#,
        r#"antigravity_prompt_rejected:image_answer: {"cowboy":{"prompt_rejected":"image_answer","antigravity_backend":{"class":"not_dispatched","dispatches":1,"transient":0,"successes":0,"refusals":[]}}}"#,
    ] {
        assert_eq!(error("antigravity", message), account("unknown_refusal"));
    }
    assert_eq!(
        error(
            "antigravity",
            r#"antigravity_turn_error: {"errorKind":"provider_model_not_found","cowboy":{"antigravity_backend":{"class":"ok"}}}"#
        ),
        Conversation
    );
}

#[test]
fn each_entry_has_a_unique_name_and_a_fixed_result() {
    for (provider, rules) in [("codex", super::CODEX), ("antigravity", super::ANTIGRAVITY)] {
        let mut names = std::collections::BTreeSet::new();
        for &(name, result) in rules.iter().chain(super::COMMON) {
            assert!(names.insert(name));
            assert_eq!(classify(provider, name), result);
            assert_eq!(
                classify(provider, &format!("{name}Extra")),
                account("unknown_refusal")
            );
        }
    }
}

#[test]
fn pinned_provider_classifications() {
    for (code, name) in [
        ("antigravity-verification-required", "verification_required"),
        ("antigravity-location-unsupported", "location_unsupported"),
        ("antigravity-rate-limited", "unknown_refusal"),
        ("antigravity-suspended", "suspended"),
        ("antigravity-policy-violation", "policy_violation"),
        ("antigravity-unknown-refusal", "unknown_refusal"),
    ] {
        assert_eq!(classify("antigravity", code), account(name));
    }
    for code in ["antigravity-step-failed", "antigravity-prompt-rejected"] {
        assert_eq!(classify("antigravity", code), account("unknown_refusal"));
    }
    assert_eq!(
        classify("codex", "provider-overloaded"),
        account("serverOverloaded")
    );
    for provider in ["codex", "antigravity"] {
        assert_eq!(classify(provider, "suspension"), account("suspended"));
        assert_eq!(
            classify(provider, "policy_violation"),
            account("policy_violation")
        );
    }
}

fn bare(provider: &str, message: &str) -> Option<Decision> {
    event(
        provider,
        &RuntimeEvent::Error {
            message: message.into(),
        },
    )
}
#[test]
fn session_messages_are_not_refusals() {
    for provider in ["codex", "antigravity"] {
        for message in [
            "This subagent can no longer be stopped.",
            "set mode: Internal error",
            "prompt blocked: uncertain effect requires acknowledgement",
            r#"{"codexErrorInfo":"newName"}"#,
            r#"{"codexErrorInfo":"contextWindowExceeded"}"#,
        ] {
            assert_eq!(bare(provider, message), None);
        }
        assert_eq!(
            error(
                provider,
                "prompt blocked: uncertain effect requires acknowledgement"
            ),
            Conversation
        );
        assert_eq!(error(provider, "newName"), account("unknown_refusal"));
    }
}
#[test]
fn only_complete_known_bare_account_signals_count() {
    assert_eq!(
        bare(
            "codex",
            r#"Internal error: {"codexErrorInfo":"serverOverloaded"}"#
        ),
        Some(account("serverOverloaded"))
    );
    assert_eq!(
        bare("antigravity", "antigravity_backend_refusal:suspended"),
        None
    );
    assert_eq!(
        bare(
            "antigravity",
            r#"antigravity_backend_refusal:suspended: {"cowboy":{"antigravity_backend":{"class":"suspended"}}}"#
        ),
        Some(account("suspended"))
    );
}
#[test]
fn codex_connection_failures_use_status() {
    for name in [
        "responseStreamDisconnected",
        "responseStreamConnectionFailed",
        "httpConnectionFailed",
        "responseTooManyFailedAttempts",
        "internalServerError",
    ] {
        let timed = account("serverOverloaded");
        assert_eq!(classify("codex", name), timed);
        for details in [
            json!({}),
            json!({"httpStatusCode":null}),
            json!({"httpStatusCode":500}),
            json!({"httpStatusCode":599}),
        ] {
            let message = format!(
                "Internal error: {}",
                json!({"codexErrorInfo":{(name):details}})
            );
            assert_eq!(error("codex", &message), timed);
            assert_eq!(error("claude-code", &message), account("unknown_refusal"));
        }
        for status in [
            json!(400),
            json!(401),
            json!(403),
            json!(429),
            json!(499),
            json!(600),
            json!("503"),
        ] {
            let message = json!({"codexErrorInfo":{(name):{"httpStatusCode":status}}}).to_string();
            assert_eq!(error("codex", &message), account("unknown_refusal"));
        }
    }
    assert_eq!(
        error(
            "codex",
            r#"Internal error: {"codexErrorInfo":"internalServerError"}"#
        ),
        account("serverOverloaded")
    );
    assert_eq!(
        error("codex", r#"{"codexErrorInfo":"invalidPrompt"}"#),
        account("unknown_refusal")
    );
}
#[test]
fn antigravity_connection_failures_need_matching_evidence() {
    for (name, status, code, timed) in [
        ("unavailable", Some("UNAVAILABLE"), None, true),
        ("http_502", None, Some(502), true),
        ("internal_500", Some("INTERNAL"), Some(500), true),
        ("unavailable_503", Some("UNAVAILABLE"), Some(503), true),
        ("unavailable_401", Some("UNAVAILABLE"), Some(401), false),
        ("http_403", None, Some(403), false),
        ("http_429", None, Some(429), false),
        ("unavailable_503", Some("UNAVAILABLE"), Some(401), false),
        (
            "permission_denied_502",
            Some("PERMISSION_DENIED"),
            Some(502),
            false,
        ),
        ("new_name", Some("NEW_NAME"), None, false),
    ] {
        let data = json!({"errorKind":"provider_step_failed","cowboy":{"antigravity_backend":{"class":"ok"},"antigravity_step_failure":{"status":status,"code":code}}});
        assert_eq!(
            error(
                "antigravity",
                &format!("antigravity_step_failed:{name}: {data}")
            ),
            account(if timed {
                "serverOverloaded"
            } else {
                "unknown_refusal"
            }),
            "{name}"
        );
    }
}
#[test]
fn no_reply_is_local_only_for_clean_antigravity_end() {
    assert_eq!(
        error(
            "antigravity",
            r#"antigravity_turn_error: {"cowboy":{"antigravity_backend":{"class":"ok"}}}"#
        ),
        Conversation
    );
    for raw in [
        r#"{"cowboy":{"antigravity_backend":{"class":"ok"},"uncertain_effect":true}}"#,
        r#"{"errorKind":"unknown","cowboy":{"antigravity_backend":{"class":"ok"}}}"#,
    ] {
        assert_eq!(
            error("antigravity", &format!("antigravity_turn_error: {raw}")),
            account("unknown_refusal")
        );
    }
}

#[test]
fn no_timed_hold_for_unbounded_rate_limits_or_conflicting_statuses() {
    for code in ["rate_limited", "antigravity-rate-limited"] {
        assert_eq!(classify("antigravity", code), account("unknown_refusal"));
    }
    for data in [
        r#"{"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":null}},"httpStatusCode":403}"#,
        r#"{"codexErrorInfo":"usageLimitExceeded","httpStatusCode":429}"#,
        r#"{"codexErrorInfo":"newName","httpStatusCode":502}"#,
    ] {
        assert_eq!(error("codex", data), account("unknown_refusal"));
    }
}
