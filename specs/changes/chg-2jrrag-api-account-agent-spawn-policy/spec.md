# Paid API accounts are owner-started only unless the owner allows agent-initiated use

## Goal

Owner request (2026-12-13): accounts billed per token (OpenAI API, Anthropic
API, Gemini API and any other `api_key` Account) must not be used by sessions
or calls that an agent starts. Only the owner starts them, unless the owner
explicitly allows agent-initiated use for that Account. The rule is a
Controller admission check, not prompt guidance.

## Decisions

1. **Policy field.** Every Account gets `agent_initiated_use`
   (`deny` | `allow`). Default: `deny` for `kind = api_key`, `allow` for
   `kind = subscription` (today's behaviour). Stored with the Account metadata
   of `chg-9vwvqw`; Accounts without metadata are treated as `api_key` when
   their Provider's method is a secret-input API key (fail closed).
2. **Who may change it.** Person-only (`chg-zq1ncj` rule): Web Settings →
   Accounts card toggle "Agents may start sessions with this account", and the
   `matrix account update` CLI. Agent callers (MCP) are refused with
   `owner_only_preference`.
3. **What counts as agent-initiated.** Any execution whose admission request
   does not come from a person caller acting interactively:
   - Matrix MCP `sessions.create`, `sessions.delegate`, `calls.start`
     (asks, reviews, design reviews, analysis, image calls);
   - subagents, swarm members, workflow agents, superagent and any child
     session started by another session;
   - automation and cron runs (they run unattended even though the owner
     approved the definition);
   - Route / auto selection (`models.resolve`, review routing, delegation
     executor choice) — such Agents are excluded from candidates.
   Owner-started interactive sessions (Web/CLI person caller), and owner
   actions on an existing session (prompt, steer, switch at next turn by the
   owner) are always allowed.
4. **Enforcement.** One Controller helper `agent_initiated_allowed(account,
   caller)` is evaluated at admission of every path in 3, after the Agent or
   legacy target resolves to a concrete Account and before any session row,
   worker, credential projection or vendor request. Refusal:
   `agent_initiated_use_denied` (typed, names the Account label, never the
   credential). Continuations of an existing child keep their original
   admission (no retroactive kill), but a new child or a new call is refused.
5. **Visibility.** Agents bound to a `deny` Account show "Owner-started only"
   in the Agents page and are filtered out of agent-facing `agents.list`
   candidate hints with `agent_initiated: false`.
6. **Defaults on rollout.** Existing api_key Accounts (OpenAI API · Personal,
   Anthropic API · Personal, Google AI Ultra · Pi is a subscription and stays
   `allow`) start as `deny`; the owner can switch them in Settings.

## Delta

### ADDED req-ap7s01: Agent-initiated use of an Account is owner-gated

In `specs/domains/accounts/provider-accounts-and-isolation.md`: every
Account has `agent_initiated_use` (default `deny` for API-key Accounts,
`allow` for subscriptions), changeable only by a person caller; every
agent-initiated session, child, call, automation run and Route selection
whose resolved Account is `deny` is refused at admission with
`agent_initiated_use_denied` before any session, worker, credential
projection or vendor request exists; owner-started interactive use is never
affected.

- Verified-by: test:components/server-runtime/src/server/agents_tests.rs::api_key_accounts_refuse_every_agent_initiated_entry_point
- Verified-by: test:components/server-runtime/src/server/agents_tests.rs::owner_started_sessions_use_deny_accounts
- Verified-by: test:components/server-agent-api/src/server/agent_api/control_tests.rs::agent_initiated_use_toggle_is_person_only
- Verified-by: test:components/server-runtime/src/server/managed_calls/selection/resolve.rs::routes_exclude_deny_accounts
- Verified-by: test:components/server-agent-api/src/server/agent_api/control/delegate.rs::delegation_refuses_an_owner_started_only_account_before_placement
- Verified-by: test:components/store/src/store/provider_accounts/agent_use.rs::api_key_accounts_default_to_deny
- Verified-by: test:components/store/src/store/provider_accounts/agent_use.rs::subscriptions_default_to_allow
- Verified-by: test:components/store/src/store/provider_accounts/agent_use.rs::missing_metadata_fails_closed_for_secret_input_providers_only

## Verification

- Verified-by: check:check-compact
