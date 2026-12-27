# Provider signals

The join binds the authenticated worker to its pinned provider, session,
epoch and account first. Use `event(provider, runtime_event)` on a Machine
error or error turn ending. It ignores unrelated events, including unknown
event kinds and untrusted updates. For a trusted, already extracted name
(such as the join fixture's signal field) use `classify(provider, name)`.
Do not classify the same failure twice. Never pass display text as a name.

Keep `Conversation` with the session. For `Account`, supply the fixed name
and any separately proven login, quota group and duration to the authority.
When `stop_workers` is true the join must also stop the running workers of
that account. The library has no effects and returns no input strings.

## Name sources

Matrix references below use 68e580ad7a unless specified. Account names come
from `next/plugins/{codex,antigravity}/account.json` at c4c190622b.
Both policies hold unlisted signals for a person. Unrecognized errors,
including malformed envelopes, become `unknown_refusal`. Codex has no
separate configured sign-in, rate or spend rule. Those errors take the
unlisted hold instead of acquiring an invented reset time.

| Source | Conversation only | Account |
| --- | --- | --- |
| [Codex v2 error names](https://github.com/openai/codex/blob/fbf7d781f43bb9753df3ea7713efb1c5b10f6741/codex-rs/app-server-protocol/schema/typescript/v2/CodexErrorInfo.ts) | contextWindowExceeded, sessionBudgetExceeded, badRequest, threadRollbackFailed, activeTurnNotSteerable, sandboxError | usageLimitExceeded and serverOverloaded retain their names. flexUnavailable maps to serverOverloaded. misalignmentPolicyViolation maps to policy_violation and stops workers. Other service, capacity, policy, authentication, transport and spend errors take the unlisted hold. |
| [Codex protocol enum](https://github.com/openai/codex/blob/fbf7d781f43bb9753df3ea7713efb1c5b10f6741/codex-rs/protocol/src/protocol.rs) | invalidPrompt (camel case of InvalidPrompt) | |
| `components/provider-runtime/packages/antigravity-acp/proxy.mjs`, `evidence.test.mjs`, `components/store/src/account_controls.rs` | image_answer, invalid_argument_400, not_found_404, provider_model_not_found | verification_required, location_unsupported, rate_limited, suspended, policy_violation, unknown_refusal. provider_auth_failed takes the unlisted hold. |
| `plugins/{codex,antigravity}/provider.json` error rules | antigravity-prompt-rejected, antigravity-step-failed | provider-overloaded and the antigravity- prefixed verification-required, location-unsupported, rate-limited, suspended, policy-violation and unknown-refusal classifications map to their configured names. |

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
errors require matching status and code, a clean backend and no violation
or uncertain effect. New step codes take the account path pending review.
