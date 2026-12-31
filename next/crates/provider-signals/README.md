# Provider signals

The join binds the authenticated worker to its pinned provider, session,
epoch and account first. Use `event(provider, runtime_event)` on a Machine
error or error turn ending. A bare Error counts only with a complete,
known account signal. Session diagnostics stay local. On a turn ending
the worker's fixed `error: prompt blocked: ` prefix is local. Unknown
event kinds and arbitrary updates are ignored. For a trusted, already extracted name
(such as the join fixture's signal field) use `classify(provider, name)`.
Do not classify the same failure twice. Never pass display text as a name.

Keep `Conversation` with the session. For `Account`, supply the fixed name
and any separately proven login, quota group and duration to the authority.
When `stop_workers` is true the join must also stop the running workers of
that account. The library has no effects and returns no input strings.

## Name sources

Matrix references below use 68e580ad7a unless specified. Account names come
from `next/plugins/{codex,antigravity}/account.json` at c4c190622b.
Both policies hold unlisted account signals for a person. As in
`components/store/src/account_controls.rs::signal_transition`, an ordinary
unclassified turn failure on Codex or Antigravity leaves the account open.
That includes an Antigravity `antigravity_turn_error` with an uncertain
effect, for example when agy dies while a command runs, or with the class
`unknown_refusal`. The matched `unknown_refusal` refusal and a failed step
with an unlisted status return `HoldSession`: the worker lives on, so only
that hold stops the queue of the session.

Conflicting evidence, malformed refusal envelopes, a listed refusal and a
step with status 401, 403 or 429 (or the matching Google name) still hold the
account for a person. So do these authentication failures: `unauthorized`,
`provider_auth_failed` and a Codex HTTP status 401 or 403 in its own field.
Two others do not, as in the old Matrix: the worker's text
`Provider authentication required - ...`, and a 403 that only the message of
`codexErrorInfo: "other"` names. The worker then ends as
crashed and its session waits for a person. An Antigravity rate limit carries no
proven reset time. Its `rate_limited` rule holds the usage group of the
turn for a person and leaves the other group open.
Never retry the failed prompt.

For Codex, httpConnectionFailed, responseStreamConnectionFailed,
responseStreamDisconnected, responseTooManyFailedAttempts and
internalServerError map to serverOverloaded when HTTP status is absent,
null or 5xx. Any other reported status requires a person. Antigravity
uses the same hold for a matching 5xx step or a status-only UNAVAILABLE,
INTERNAL or DEADLINE_EXCEEDED step (see `antigravity-acp/evidence.mjs`,
`stepFailureCode` and `AUTO_CONTINUE_5XX_STATUSES`). A clean
antigravity_turn_error with backend class ok and no errorKind is local.
A display classification alone cannot prove a local step failure.

The host and plugin policies give serverOverloaded an account-wide 60 s
hold. The authority still needs persistent per-account failure history
to escalate the third failure in ten minutes. This pure function counts
nothing. The join must report each distinct failure once.

| Source | Conversation only | Account |
| --- | --- | --- |
| [Codex v2 error names](https://github.com/openai/codex/blob/fbf7d781f43bb9753df3ea7713efb1c5b10f6741/codex-rs/app-server-protocol/schema/typescript/v2/CodexErrorInfo.ts) | contextWindowExceeded, sessionBudgetExceeded, badRequest, threadRollbackFailed, activeTurnNotSteerable, sandboxError | usageLimitExceeded and serverOverloaded retain their names. flexUnavailable maps to serverOverloaded. misalignmentPolicyViolation maps to policy_violation and stops workers. See the connection rules above. Other service, policy, authentication and spend errors need a person. |
| [Codex protocol enum](https://github.com/openai/codex/blob/fbf7d781f43bb9753df3ea7713efb1c5b10f6741/codex-rs/protocol/src/protocol.rs) | | invalidPrompt can include a [content policy violation](https://github.com/openai/codex/blob/fbf7d781f43bb9753df3ea7713efb1c5b10f6741/codex-rs/protocol/src/error.rs#L656). |
| `components/provider-runtime/packages/antigravity-acp/proxy.mjs`, `evidence.test.mjs`, `components/store/src/account_controls.rs` | image_answer, invalid_argument_400, not_found_404, provider_model_not_found. Session hold: matched unknown_refusal, other step codes | verification_required, location_unsupported, rate_limited, suspended, policy_violation. provider_auth_failed takes the unlisted hold. |
| `plugins/{codex,antigravity}/provider.json` error rules | | provider-overloaded and the antigravity- prefixed verification-required, location-unsupported, suspended, policy-violation and unknown-refusal classifications map to their configured names. |

The join adapter at 20383fafd4 (`next/crates/service/tests/joined.rs`,
`refusal_scope`) also uses normalized names across providers. Its
`toolError` and `toolFailure` denote conversation tool failures (Matrix
`antigravity-acp/facade-tools.mjs`, ToolError). Its `sandboxFailure`
aliases Codex sandboxError. Both providers accept these aliases, sandboxError
and badRequest as local. The adapter's suspension aliases suspended.
Only suspended and policy_violation, including their aliases, require stops.
A policy restriction alone does not establish a violation.

Wire examples come from `src/acp_session_conformance_tests.rs` and
`components/store/src/account_controls_tests.rs`. Antigravity local step
errors require matching status and code, a clean backend and no violation.
New step codes hold the session.

## Claude (classification only, admission stays closed)

The bare-error exception above is for Codex and Antigravity. For Claude
a bare error, an error ending, a crash or a refused start defaults to
`unknown_refusal` for a person. No duration, retry or stop is proposed.
Only the fixed ACP authentication prefix and terminal
`errorKind: oauth_org_not_allowed` mean `login_rejected`. The authority
needs the original Machine and sign-in generation to allow a newer
sign-in to lift this hold. Missing evidence requires a person.

The terminal codes `verification_required`, `account_on_hold`,
`authentication_failed`, `invalid_request` and `rate_limit` all require
a person. See components/store/src/account_controls/claude_hold.rs
and claude_refusal.rs at 68e580ad7a for the positive and negative samples.
The last three are deliberately stricter here. A turn ending in
`Refusal` or `refusal` returns `HoldSession` (docs/claude-refusals.md).
The exact recycled crash marker `model refusal` has the same scope.
The service persists that pause before acknowledging the frame. A person
can dismiss the hold without removing queued text.
Only EndTurn, MaxTokens, MaxTurnRequests and Cancelled (including their
snake_case wire spellings) end without a signal. An unfamiliar ending
requires account review. Text in updates cannot establish a refusal.
