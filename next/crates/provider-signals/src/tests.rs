use super::{
    Decision::{self, Account, Conversation, HoldSession},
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
            if class == "unknown_refusal" {
                HoldSession
            } else {
                account(class)
            }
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
            let scoped = match provider {
                "codex" => !message.contains("codexErrorInfo"),
                "antigravity" => !message.starts_with("antigravity_"),
                _ => false,
            };
            assert_eq!(
                error(provider, message),
                if scoped {
                    Conversation
                } else {
                    account("unknown_refusal")
                }
            );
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
        ("antigravity-rate-limited", "rate_limited"),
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
        assert_eq!(error(provider, "newName"), Conversation);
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
    assert_eq!(
        error(
            "antigravity",
            r#"antigravity_turn_error: {"errorKind":"unknown","cowboy":{"antigravity_backend":{"class":"ok"}}}"#
        ),
        account("unknown_refusal")
    );
}

// `signal_transition` in components/store/src/account_controls.rs changes no
// account for these. The endings are those of `failOpenPrompts` in the proxy.
#[test]
fn a_local_antigravity_failure_leaves_the_account_open() {
    for class in ["ok", "unknown_refusal"] {
        for uncertain in [None, Some("process/start")] {
            let mut data = json!({"message":"Antigravity ended before finishing the turn.",
                "cowboy":{"antigravity_backend":{"class":class,"refusals":[]}}});
            if let Some(effect) = uncertain {
                data["cowboy"]["uncertain_effect"] = json!(effect);
            }
            let ending = format!("antigravity_turn_error: {data}");
            assert_eq!(error("antigravity", &ending), Conversation, "{ending}");
        }
    }
    // The worker lives on after a failed step, so its queue waits.
    for (name, status, code) in [
        (
            "failed_precondition_400",
            Some("FAILED_PRECONDITION"),
            Some(400),
        ),
        ("unknown", Some("UNKNOWN"), None),
        ("http_418", None, Some(418)),
    ] {
        let data = json!({"errorKind":"provider_step_failed","cowboy":{"antigravity_backend":{"class":"ok"},"antigravity_step_failure":{"status":status,"code":code}}});
        assert_eq!(
            error(
                "antigravity",
                &format!("antigravity_step_failed:{name}: {data}")
            ),
            HoldSession,
            "{name}"
        );
    }
}

#[test]
fn a_proven_refusal_never_passes_as_a_local_failure() {
    let mut endings = Vec::new();
    for class in [
        "verification_required",
        "location_unsupported",
        "rate_limited",
        "suspended",
        "new_class",
    ] {
        endings.push(("antigravity_turn_error".to_owned(), json!({"cowboy":{"uncertain_effect":"process/start","antigravity_backend":{"class":class}}})));
    }
    let refused =
        json!([{"status":"PERMISSION_DENIED","code":403,"reasons":["VALIDATION_REQUIRED"]}]);
    for class in ["ok", "unknown_refusal"] {
        endings.push((
            "antigravity_turn_error".to_owned(),
            json!({"cowboy":{"antigravity_backend":{"class":class,"refusals":refused}}}),
        ));
        endings.push(("antigravity_turn_error".to_owned(), json!({"cowboy":{"policy_violation":"read_file","antigravity_backend":{"class":class}}})));
        endings.push(("antigravity_turn_error".to_owned(), json!({"errorKind":"provider_auth_failed","cowboy":{"uncertain_effect":"process/start","antigravity_backend":{"class":class}}})));
    }
    for (name, status, code) in [
        ("resource_exhausted", Some("RESOURCE_EXHAUSTED"), None),
        (
            "resource_exhausted_400",
            Some("RESOURCE_EXHAUSTED"),
            Some(400),
        ),
        ("unauthenticated", Some("UNAUTHENTICATED"), None),
        ("permission_denied", Some("PERMISSION_DENIED"), None),
        ("http_401", None, Some(401)),
        ("unknown_403", Some("UNKNOWN"), Some(403)),
        ("unknown_429", Some("UNKNOWN"), Some(429)),
    ] {
        endings.push((
            format!("antigravity_step_failed:{name}"),
            json!({"errorKind":"provider_step_failed","cowboy":{"antigravity_backend":{"class":"ok"},"antigravity_step_failure":{"status":status,"code":code}}}),
        ));
    }
    for (header, data) in endings {
        assert_eq!(
            error("antigravity", &format!("{header}: {data}")),
            account("unknown_refusal"),
            "{header} {data}"
        );
    }
    let data = json!({"cowboy":{"uncertain_effect":"process/start","antigravity_backend":{"class":"suspended"}}});
    assert_eq!(
        error(
            "antigravity",
            &format!("antigravity_backend_refusal:suspended: {data}")
        ),
        account("suspended")
    );
}

#[test]
fn no_timed_hold_for_unbounded_rate_limits_or_conflicting_statuses() {
    for code in ["rate_limited", "antigravity-rate-limited"] {
        // The policy holds the usage group for a person.
        assert_eq!(classify("antigravity", code), account("rate_limited"));
    }
    for data in [
        r#"{"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":null}},"httpStatusCode":403}"#,
        r#"{"codexErrorInfo":"usageLimitExceeded","httpStatusCode":429}"#,
        r#"{"codexErrorInfo":"newName","httpStatusCode":502}"#,
    ] {
        assert_eq!(error("codex", data), account("unknown_refusal"));
    }
}

// Samples from components/store/src/account_controls/claude_hold.rs at
// 68e580ad7ad79c634f211474a3e522253b27a265. The new policy also holds
// unknown failures, quota and the two formerly ambiguous account failures.
#[test]
fn claude_refusals() {
    for (sample, name) in [
        (
            r#"error: Provider authentication required - Claude Code credentials expired: "Authentication required""#,
            "login_rejected",
        ),
        (
            r#"error: Internal error: disabled: {"errorKind":"oauth_org_not_allowed"}"#,
            "login_rejected",
        ),
        (
            r#"error: Internal error: held: {"errorKind":"account_on_hold"}"#,
            "account_on_hold",
        ),
        (
            r#"error: Internal error: limit: {"errorKind":"rate_limit"}"#,
            "rate_limit",
        ),
        (
            r#"error: Internal error: 403: {"errorKind":"authentication_failed"}"#,
            "authentication_failed",
        ),
        (
            r#"error: Internal error: disabled: {"errorKind":"invalid_request"}"#,
            "invalid_request",
        ),
        (
            r#"acp connection: Internal error: no replies: {"errorKind":"verification_required"}"#,
            "verification_required",
        ),
        (
            r#"error: Internal error: new: {"errorKind":"something_new"}"#,
            "unknown_refusal",
        ),
        (
            r#"error: Internal error: it printed: {"errorKind":"verification_required"}: {"errorKind":"server_error"}"#,
            "unknown_refusal",
        ),
        (
            r#"error: Internal error: region: {"errorKind":"unsupported_region"}"#,
            "unknown_refusal",
        ),
        ("error: Please run /login", "unknown_refusal"),
        (
            "error: the model said Provider authentication required - x",
            "unknown_refusal",
        ),
        (
            "error: Internal error: verification_required: {}",
            "unknown_refusal",
        ),
        ("serverOverloaded", "unknown_refusal"),
    ] {
        let expected = Some(account(name));
        for provider in ["claude-code", "claude"] {
            let raw = sample.strip_prefix("error: ").unwrap_or(sample);
            assert_eq!(error(provider, raw), account(name), "{sample}");
            assert_eq!(
                event(
                    provider,
                    &RuntimeEvent::Error {
                        message: sample.into()
                    }
                ),
                expected,
                "{sample}"
            );
            assert_eq!(
                event(
                    provider,
                    &RuntimeEvent::Status {
                        state: machine_wire::WorkerState::Crashed,
                        detail: Some(sample.into())
                    }
                ),
                expected,
                "{sample}"
            );
            assert_eq!(
                event(
                    provider,
                    &RuntimeEvent::Update {
                        update: json!({"text":sample}),
                        cmid: None
                    }
                ),
                None
            );
        }
    }
}

#[test]
fn claude_answer_and_normal_endings() {
    let end = |reason: &str| {
        event(
            "claude-code",
            &RuntimeEvent::TurnEnded {
                turn_id: "t".into(),
                stop_reason: reason.into(),
                usage: None,
            },
        )
    };
    for reason in ["Refusal", "refusal"] {
        assert_eq!(end(reason), Some(Decision::HoldSession));
    }
    for reason in [
        "EndTurn",
        "end_turn",
        "MaxTokens",
        "max_tokens",
        "MaxTurnRequests",
        "max_turn_requests",
        "Cancelled",
        "cancelled",
    ] {
        assert_eq!(end(reason), None, "{reason}");
    }
    for reason in [
        "error",
        "error:",
        "error: Refusal",
        "error: serverOverloaded",
        "Unknown",
        "Error",
        "refused",
        "invented",
        "",
        "EndTurn ",
        "verification_required",
        "the model quoted worker sess-1 exited before readiness: Refusal",
    ] {
        assert_eq!(end(reason), Some(account("unknown_refusal")), "{reason}");
    }
}

#[test]
fn claude_start_wrappers() {
    let ended = r#"Internal error: no replies: {"errorKind":"verification_required"}"#;
    for wrapper in ["exited", "entered Some(Crashed)", "entered Some(Exited)"] {
        let detail = format!("worker sess-1 {wrapper} before readiness: acp connection: {ended}");
        for raw in [
            detail.clone(),
            format!("fallback after generation launch failed: {detail}: {detail}"),
        ] {
            assert_eq!(
                super::claude::failure(Some(&raw)),
                account("verification_required")
            );
        }
    }
    assert_eq!(super::claude::failure(None), account("unknown_refusal"));
    assert_eq!(
        super::claude::failure(Some(
            "acp connection: Provider authentication required - Claude Code credentials expired"
        )),
        account("login_rejected")
    );
}

// src/acp_prompt_finish.rs, cancelled_during_retry_latches_recycle_error_on_err_and_refusal_only
// and src/acp.rs at 68e580ad7a. A recycled refusal can surface as a crash.
#[test]
fn claude_recycled_refusal() {
    use machine_wire::WorkerState;
    for (detail, expected) in [
        (Some("model refusal"), Decision::HoldSession),
        (Some("unknown model refusal"), account("unknown_refusal")),
        (None, account("unknown_refusal")),
    ] {
        assert_eq!(
            event(
                "claude-code",
                &RuntimeEvent::Status {
                    state: WorkerState::Crashed,
                    detail: detail.map(Into::into)
                }
            ),
            Some(expected)
        );
    }
}

#[test]
fn claude_codes_do_not_inherit_timed_holds_or_stops() {
    for provider in [
        "Claude",
        "claude-code",
        "claude-deepseek",
        "matrix-pi-anthropic",
        "anthropic",
    ] {
        assert_eq!(
            classify(provider, "oauth_org_not_allowed"),
            account("login_rejected")
        );
        for kind in [
            "verification_required",
            "account_on_hold",
            "authentication_failed",
            "invalid_request",
            "rate_limit",
        ] {
            assert_eq!(classify(provider, kind), account(kind));
        }
        for kind in [
            "serverOverloaded",
            "policy_violation",
            "suspended",
            "badRequest",
            "unknown",
        ] {
            assert_eq!(classify(provider, kind), account("unknown_refusal"));
        }
    }
}
#[test]
fn only_codex_and_only_unauthorized_refuses_the_credential_of_a_worker() {
    use crate::{credential_failure, credential_refused};
    let turn = |raw: &str| RuntimeEvent::TurnEnded {
        turn_id: "turn".into(),
        stop_reason: format!("error: {raw}"),
        usage: None,
    };
    for raw in [
        r#"Internal error: {"codexErrorInfo":"unauthorized"}"#,
        r#"Internal error: {"codexErrorInfo":{"responseStreamConnectionFailed":{"httpStatusCode":401}}}"#,
    ] {
        assert!(credential_refused("codex", &turn(raw)), "{raw}");
        assert!(credential_failure("codex", Some(raw)), "{raw}");
        assert!(!credential_refused("antigravity", &turn(raw)), "{raw}");
    }
    for raw in [
        r#"Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#,
        r#"Internal error: {"codexErrorInfo":"misalignmentPolicyViolation"}"#,
        r#"Internal error: {"codexErrorInfo":{"responseStreamConnectionFailed":{"httpStatusCode":403}}}"#,
        "Internal error: unauthorized",
    ] {
        assert!(!credential_refused("codex", &turn(raw)), "{raw}");
        assert!(!credential_failure("codex", Some(raw)), "{raw}");
    }
    assert!(!credential_failure("codex", None));
}

#[test]
fn ordinary_failure_is_not_evidence_against_other_sessions() {
    for provider in ["codex", "antigravity"] {
        assert_eq!(error(provider, "unexpected local failure"), Conversation);
    }
    assert_eq!(
        error("codex", r#"{"codexErrorInfo":"newName"}"#),
        Conversation
    );
    assert_eq!(
        error("codex", r#"{"codexErrorInfo":"unauthorized"}"#),
        account("unknown_refusal")
    );
    assert_eq!(
        error(
            "antigravity",
            r#"antigravity_backend_refusal:unknown_refusal: {"cowboy":{"antigravity_backend":{"class":"unknown_refusal"}}}"#
        ),
        HoldSession
    );
}
