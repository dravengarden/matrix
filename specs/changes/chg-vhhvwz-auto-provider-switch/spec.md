# Automatic provider switching for Matrix sessions

## Context

When a Provider account runs out of quota or becomes unusable during an
interactive session today, Matrix parks the session's queue and waits for the
owner to intervene manually (`chg-dn35k8` Decision 19). Because an active
session cannot yet switch Providers in place on `main` (`b6a9099b2`), moving to
another Provider requires creating a new session via Replace / Continue in new
agent (`components/server-runtime/src/server/session_context.rs`), which strands
delegated work and forces manual effort every time a quota window closes.

The owner asked for automatic Provider switching:

> When a Provider is used up, Matrix should switch the session to another
> Provider automatically, using a session-selectable supervisor spanning
> multiple Providers that handles common failures such as moving to a model of
> similar capability when quota runs short — without breaking when the
> supervisor's own quota runs out, and aligned with the refactoring in progress.

### Current codebase foundations and constraints (`main` `b6a9099b2`)

1. **Session agents (`specs/architecture/session-agents.md`, `chg-y04py9`,
   `chg-0hf36e`).** Phase S1 has shipped: `session_agents`,
   `session_agent_segments`, `session_agent_advances`, Machine protocol 73 +
   Direct era fence, `AgentAdvanceDriver`
   (`src/remote_runtime/session_agent_advance.rs`), split-binding retention
   (`retain_split_binding`), colocated attestation, and the non-destructive
   `agent_switched` transcript marker (`req-sg1a09`). Phase S3 (`chg-0hf36e`:
   `session_work` view, admission locks, durable approvals, durable peer and
   approval notice ledgers) is specified but not shipped. Phase S2 (manual
   in-place switch, dormancy hibernation, agent-scoped cache reset, Turn-0
   digest, relaxing queue emptiness for unclaimed rows) is specified at high
   level in `chg-y04py9` and not built. Crucially, S1's `AdvanceSessionAgent`
   advances on a single `meta.machine_id` (runtime Machine).
2. **Quota holds and usage (`req-a8k4mg`, `req-p8v4km`, `req-y20001`).**
   Per-group `QuotaHolds` (`components/store/src/account_controls/quota_hold.rs`,
   `components/server-accounts/src/server/provider_accounts/controls/quota.rs`)
   decide dispatch in the Controller and replicate to the `quota-hold` actor in
   `home.sqlite3`. However, `turn_end_listener` (`controls/reconcile.rs:58`)
   currently observes only `named_only` Providers (`antigravity`), so Codex,
   Claude Code, Matrix-Pi, Grok and DeepSeek turn failures do not yet feed a
   shared hold state.
3. **Agents, model facts and placement (`chg-dn35k8`, `chg-9vwvqw`,
   `chg-tn61bc`, `chg-m084ea`, `chg-qrmhf1`).** An owner-named **Agent**
   already binds `{runtime, backend, account, model, effort, policy}`.
   `models/models.json` holds verified model facts; `models/routing.json` holds
   curated per-class routing rows; `models/catalog.json` currently has empty
   automated `tiers` because candidates do not yet share enough scored tasks
   (`models/report.md`). Official Claude (`claude-code` and
   `matrix-pi-anthropic`) is restricted to OVH with `NoInet6Sockets`,
   `StaticIpv4`, `NativePassthrough` and `NativeOwned` (`req-v2f001`,
   `req-v2a102`, `req-ev1a05`).
4. **Hub sunset and Actor ABI (`chg-zvd8v2`, `chg-n24pzc` on
   `origin/matrix/hub-sunset-plan`).** All business state is moving out of
   `src/core` (`HubInner`) into Rust actors and Packs committed via K1/K2/K3 in
   `home.sqlite3`. New logic must not add fields to `HubInner` or new legacy
   main-Store tables; pure Rust rules plus a ledger actor are required.
5. **Existing naming.** `src/supervisor.rs` (`docs/architecture/03-supervisor.md`)
   already owns the name **Supervisor** for worker process lifetime, and
   `src/core/hub_superagent.rs` (`superagent` preference scope) owns
   **Super-agent** for post-turn model-backed follow-up coordination.

### Real shape of quota and error signals per Provider

| Provider | Turn-level quota / failure signals in code & tests | Proactive usage observations | Placement & split limits |
| --- | --- | --- | --- |
| `antigravity` | `antigravity-acp/evidence.mjs` + `proxy.mjs` emit structured JSON-RPC errors: `antigravity_backend_refusal:{rate_limited, verification_required, location_unsupported, suspended, unknown_refusal}`, `antigravity_policy_violation:<tool>`, `antigravity_prompt_rejected:image_answer` (`not_dispatched`, zero dispatches), and `antigravity_step_failed:<code>` (`provider_step_failed`, bounded in-turn auto-continue up to 2 tries; `401/403` and `MODEL_NOT_FOUND` non-recoverable). Feeds `account_controls` + `QuotaHolds` per group (`gemini` vs `claude_gpt`, account-wide for `argon`/`orchestrator`/unknown). | `agy-proxy --cowboy-usage` (`usage.mjs`): `rateLimitsByLimitId` with `limitName` (`Gemini Models`, `Claude and GPT models`), `usedPercent`, `resetsAt` (5h & weekly). | Split (`jsonrpc_v1`) and colocated direct-native on tagged hosts (`antigravity-runtime`). |
| `codex` | `plugins/codex/provider.json` `error_rules`: `serverOverloaded` → `provider-overloaded` (`keep_worker_alive: true`, never replayed because tools may have run; `src/acp_session_conformance_tests.rs:1867`). Quota exhaustion (`429` / usage limit) currently surfaces as unclassified ACP error text; auth failure as ACP `-32000` (`auth_required`) or `token_expired` / `401`. | `plugins/codex/collector/index.js` (`account/rateLimits/read`): `windowDurationMins` (300, 10080), `usedPercent`, `resetsAt`, boolean blockers (`ordinaryUsageAllowed == false`, `rateLimitReachedType != null`, `spendControlReached == true`; `sol_delegation/gate/quota.rs:60-115`), reset credits. | Split (`jsonrpc_v1`) and colocated on Hawk/Falcon/OVH. |
| `claude-code` | `src/acp.rs:1023,3698-3785`: SDK `system/api_error` with `{error: {status: 429, rateLimits: {rateLimitType, resetsAt}}, retryInMs}`; waits longer than `WATCHDOG_IDLE` settle as `BackoffVerdict::Hopeless` (`src/acp_session_conformance_tests.rs:1117`). Adapter also defines ACP `-32003` (`quotaExceeded`) and `/_meta/_claude~1rateLimit` (`plugins/claude-code/host.json:63`). `error_rules`: `provider-context-limit`, `provider-empty-stream`, `provider-stream-interrupted`, `provider-incomplete-tool-call`. | `plugins/claude-code/collector/usage.js`: `five_hour`, `seven_day`, `seven_day_opus`, `seven_day_sonnet`, `weekly_scoped`, `extra_usage`. **Must never add new polls or background Anthropic requests.** Rate limits hold the whole account (`chg-n24pzc`). | **OVH only** (`egress-ovh`, `ipv4-static`, `NoInet6Sockets`, `NativePassthrough`, `NativeOwned`). Split (`jsonrpc_v1`) to Hawk/Falcon workspaces. |
| `matrix-pi-{openai,anthropic,gemini,deepseek}` | Passive `_meta.quota.rate_limit` (`req-p8v4km`, `matrix-pi-extension.mjs:20-34`, `request_observation/tests.rs:638`) carries `{provider, status, observed_at, headers}` (`anthropic-ratelimit-*`, `x-ratelimit-*`, `retry-after`) on completion and model error including `429` and `5xx`; retains `last_429`. `error_rules`: `provider-context-limit`. | Passive token/cost estimates (`req-d4t7wk`) and last observed rate-limit headers (`req-z9n3ka`); `matrix-pi-deepseek` also uses DeepSeek balance collector. | All support Split (`jsonrpc_v1`). `matrix-pi-anthropic` is API-key-only on **OVH only** (`execution_required: true`). `matrix-pi-gemini` requires `Floor::Ultra`. Paid API accounts require explicit opt-in. |
| `claude-deepseek`, `codex-deepseek`, `deepseek-harness` | `error_rules`: `provider-context-limit` (plus `provider-empty-stream`, `provider-incomplete-tool-call` on `claude-deepseek`). Balance exhaustion surfaces as API error / collector state. | `plugins/claude-deepseek/collector/index.js`: `status: "available" | "exhausted"`, `isAvailable`, `balanceInfos`. | `deepseek-harness` supports Split (`jsonrpc_v1`); `claude-deepseek` and `codex-deepseek` have `execution: null` (colocated only). `claude-deepseek` requires attested Anthropic egress denial (`req-v2a102`). |
| `grok` | No `error_rules` yet; auth expiry via ACP `-32000` / `AuthenticationRequired`. | `plugins/grok/collector/index.js`: `creditUsagePercent`, reset credits (`_x.ai/billing`). | `execution: null` (colocated only). |

### External prior art (primary sources)

- **LiteLLM Router** ([Routing](https://docs.litellm.ai/docs/routing), [Proxy Reliability](https://docs.litellm.ai/docs/proxy/reliability)): separates per-deployment cooldowns (`cooldown_time`, `allowed_fails` / `allowed_fails_policy`, honoring `Retry-After`) from same-group retries and cross-model `fallbacks` / `context_window_fallbacks`. LiteLLM explicitly warns that mid-stream failover starts a second stream and duplicates output — acceptable for stateless chat retries, unsafe for stateful coding agents with side-effectful tools.
- **OpenRouter** ([Model Fallbacks](https://openrouter.ai/docs/guides/routing/model-fallbacks)): splits automatic provider-level failover for one model from an opt-in ordered `models` fallback list (`allow_fallbacks`), and distinguishes pre-stream non-200 errors (safe to fail over) from mid-stream errors (cannot be silently restarted).
- **Portkey AI Gateway** ([Fallbacks](https://docs.portkey.ai/docs/product/ai-gateway/fallbacks)) and **Cloudflare AI Gateway** ([Fallbacks](https://developers.cloudflare.com/ai-gateway/configuration/fallbacks/)): use explicit status-code triggers (`429`, `500`, `503`), sticky session affinity to protect caches, and response step metadata (`cf-aig-step`) to audit which target served each turn.
- **Erlang/OTP Supervisor Behaviour** ([Design Principles](https://www.erlang.org/doc/system/sup_princ.html), [`supervisor` manual](https://www.erlang.org/doc/apps/stdlib/supervisor.html)): keeps supervision strictly deterministic and separate from worker logic, bounding restarts with a sliding-window intensity cap (`intensity` restarts in `period` seconds) that stops retrying and escalates rather than looping indefinitely.
- **Circuit Breaker Pattern** ([Martin Fowler — CircuitBreaker](https://martinfowler.com/bliki/CircuitBreaker.html), [Resilience4j CircuitBreaker](https://resilience4j.readme.io/docs/circuitbreaker)): `Closed → Open → Half-Open` with sliding-window thresholds and bounded recovery probes. Matrix's existing `QuotaHolds` `probe_due` (`req-a8k4mg`) already implements `Half-Open` using real user dispatches rather than synthetic background probes.
- **Vendor error contracts** ([Anthropic Errors](https://platform.claude.com/docs/en/api/errors), [Anthropic Rate Limits](https://platform.claude.com/docs/en/api/rate-limits), [OpenAI Error Codes](https://platform.openai.com/docs/guides/error-codes), [OpenAI Rate Limits](https://platform.openai.com/docs/guides/rate-limits), [Google Cloud API Errors](https://cloud.google.com/apis/design/errors), [Gemini API Troubleshooting](https://ai.google.dev/gemini-api/docs/troubleshooting)): cleanly distinguish account quota/rate limits (`429` / `RESOURCE_EXHAUSTED` with reset/retry-after), global overload (`529 overloaded_error` / `503 UNAVAILABLE`), billing/spend caps (`402` / `enforced_spend_limit_reached`), authentication (`401`/`403`), and context length (`400` / `context_length_exceeded`).

The decisive difference for Matrix is that coding sessions hold **mutable
worktrees, long prompt caches, delegated work and non-idempotent tool effects**.
Matrix therefore adapts gateway fallback lists, OTP restart-intensity bounds and
circuit breakers strictly to **dormant turn boundaries**, never replaying a turn
with uncertain effects.

## Options & Trade-offs

### 1. What the failover controller is

| Option | Summary | Verdict |
| --- | --- | --- |
| A. Model-backed supervisor agent | An LLM watches session failures and decides which Provider/model to switch to | **Rejected.** Fails when all models are out of quota (infinite regress, violates Fixed Rule 4), burns tokens/latency on every failure, cannot be trusted with safety floors or at-most-once fences, and risks extra background traffic. |
| B. Purely deterministic policy + durable actor | A pure Rust rule crate driven by a ledger actor (`failover:<session_id>`) makes every switching, eligibility, anti-flap and parking decision from structured facts; zero LLM tokens | **Chosen (Core).** Works identically when every model is out of quota, respects all placement/Claude floors by construction, fits `chg-n24pzc` Hub sunset with zero Hub state, and is exhaustively testable. |
| C. Hybrid (deterministic core + optional non-blocking diagnostic advisor) | Deterministic core owns 100% of switching and parking; an optional, strictly non-blocking LLM call (`analyst` role) may later summarize repeated opaque non-quota failures after the session is already parked | **Best alternative / deferred extension (Slice 6).** Preserves all safety guarantees because the advisor never holds switch authority and cleanly no-ops whenever advisory models lack quota. Not required for automatic Provider switching. |

### 2. What a failover list names

| Option | Summary | Verdict |
| --- | --- | --- |
| A. Raw Provider / model-tier strings | Profile lists `"codex"`, `"antigravity"`, and picks an account implicitly | **Rejected.** Re-introduces implicit account selection (`chg-dn35k8`), cannot order two accounts of one Provider, and blurs explicit opt-in for Claude and paid API keys. |
| B. Ordered owner-owned Agents (`agent_id[]`) | Profile lists concrete `chg-dn35k8` Agents (each binding runtime, backend, account, model, effort and policy) | **Chosen.** Supports multi-account failover within one Provider, makes Claude and paid-API opt-in explicit per entry, and reuses Agent admission and floor checks unchanged. |

### 3. Product naming (no clash with `src/supervisor.rs` or `superagent`)

- **Chosen name:** **Failover Profile** (short UI label: **Failover**; pure
  crate: `components/failover-rules`; actor: `failover:<session_id>`). Plain
  English, matches `chg-n24pzc` actor naming, does not collide with the process
  **Supervisor** (`src/supervisor.rs`), **Super-agent** (`hub_superagent.rs`) or
  managed-call **Routes**, and accurately communicates that switching is
  deterministic policy rather than an always-on LLM burning quota.
- **Best alternative:** **Guardian** (or **Steward**) if the owner prefers a
  single-word noun reflecting the "session watcher" mental model (captured in
  Owner Open Question P1).

## Decision & Invariants

### Core invariants (fixed rules)

1. **Claude account protection.** Official Claude (`claude-code` and
   `matrix-pi-anthropic`) stays pinned exclusively to OVH (`NoInet6Sockets`,
   `StaticIpv4`, `NativePassthrough`, `NativeOwned`, Guard A AND Guard B).
   Automatic failover never adds background polls, probes or keepalives to
   Anthropic, never increases concurrency per Claude account, never emits prompt
   bursts, and never replays an uncertain Claude turn. A Claude Agent is
   **never** an automatic failover target unless the owner explicitly adds that
   Claude Agent to the session's Failover Profile.
2. **At-most-once delivery and dormancy.** A switch happens **only** when the
   session is dormant (no running turn, no pending tool permission or
   elicitation, no open notice dispatch attempt, no active native background
   tasks or unknown worker pins, no `session_delivery_hold`, no unresolved
   uncertain effect). A switch never loses or duplicates a queued prompt or
   completion notice, and never occurs mid-turn while effects may still happen.
3. **Anti-flapping and owner control.** Bounded switch intensity, per-candidate
   holds/circuit breakers and return hysteresis prevent loops. Every switch
   appends a clear `agent_switched` transcript boundary explaining what changed
   and why. The owner can turn failover off globally (`sessions.auto_failover`)
   or per session/folder, pin a session in place, and manually switch back at
   any time.
4. **Zero-quota resilience.** Every switching, skipping, parking and wake-arming
   decision uses zero LLM tokens and zero Provider RPCs. When every candidate is
   out of quota, Matrix deterministically parks the session with the earliest
   known reset time and waits.
5. **No new legacy Hub state.** All failover rules live in a pure, I/O-free Rust
   crate (`components/failover-rules`, verified by a dependency check just like
   `chg-n24pzc` Stage 2). Durable per-session failover state lives in a ledger
   actor (`failover:<session_id>`) in `home.sqlite3`, never in `HubInner` or new
   legacy main-Store tables.
6. **Interactive sessions only.** Following `chg-y04py9` Invariant 3 and
   `chg-dn35k8` Decision 18, in-place automatic switching applies only to
   owner-interactive sessions. Managed-call children, automation runs,
   orchestrated children (subagents, swarm members, workflow agents) and system
   sessions are never switched in place; they continue to use creation-time
   Routes (`chg-tn61bc`) and report typed `account_unavailable` outcomes to
   their owner.
7. **Reconciliation with `chg-dn35k8` Decision 19 and `chg-m084ea` `req-v2a106`.**
   Sessions with failover **Off** (the default) keep `chg-dn35k8` Decision 19
   verbatim (pause and wait for the owner). Automatic switching occurs **only**
   under an owner-configured Failover Profile, and every switch rebuilds the
   full invocation intent and re-runs all admission, placement and safety-floor
   checks (`req-v2a101`, `req-v2a106`) before any effect.

### Deterministic engine vs optional model-backed advisor

| Responsibility | Owner | Needs model quota? | Behavior when all models have 0 quota |
| --- | --- | --- | --- |
| Classify structured runtime/account errors and quota holds | Deterministic crate (`failover-rules`) | No | Continues normally |
| Check candidate eligibility (floors, placement, Claude opt-in, paid-API opt-in, capability band, health, circuit breaker) | Deterministic crate + `AdmissionEvaluator` | No | Continues normally |
| Decide switch vs stay vs park vs require-human | `failover:<session_id>` actor (K1) | No | Transitions to `ParkedAllExhausted`, computes earliest reset time, arms one durable `Wake` |
| Execute dormant switch (`AdvanceSessionAgent`, marker, Turn-0 digest) | Controller S2 effect handler (K2) | No | Not invoked when parked; digest is pure Rust (`handoff_digest`) |
| Optional summary of repeated opaque non-quota crashes (deferred Slice 6) | Non-blocking `analyst` managed call (non-Claude, read-only) | Yes | **Skipped cleanly (no-op)**; deterministic park banner and raw error code remain visible |

Because the switching controller never invokes a model, the question "how does
the supervisor switch when its own quota runs out?" is eliminated by
construction.

### Configuration model (smallest useful set)

Failover Profiles are owner-scoped, revisioned and **person-only** to create,
edit or delete (`owner_only_preference` per `req-a8k4mc` and `chg-dn35k8`
Decision 33, enforced in both MCP and HTTP). An agent over Matrix MCP may only
read profiles/state and **narrow** its own session (`pinned: true` or
`failover: off`), never widen onto Claude, paid APIs or another profile.

#### Failover Profile schema (5 owner-facing fields)

| Field | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` / `name` | `fp-<6-char>` (`model::short_id`) + string | — | Stable immutable ID and display name |
| `candidates` | ordered `agent_id[]` (1–8 owner Agents) | required | Explicit fallback order across Providers/Accounts. Claude and `billing == "api"` Agents require explicit inclusion (with UI warning badge); unlisted Agents are never chosen. |
| `capability_floor` | `"same_tier"` \| `"allow_one_step_down"` \| `"any_listed"` | `"same_tier"` | Minimum capability similarity relative to the session's current model band. |
| `trigger` | `"on_exhaustion"` \| `"conserve_headroom"` | `"on_exhaustion"` | Switch only on hard exhaustion/hold, or proactively when cached usage reaches `headroom_floor_percent` (fixed 95% used / 5% remaining, cache-only, never polls). |
| `return_policy` | `"manual"` \| `"auto_when_recovered"` | `"manual"` | Stay on fallback until manual Switch Back, or auto-return to a higher-priority candidate after recovery + hysteresis dwell. |

#### Precedence (default → folder → session)

1. **Service kill switch:** `sessions.auto_failover` in Service config
   (`src/config.rs`, live, default `false` during rollout, then `true`). Turning
   it off halts all automatic switches immediately while keeping manual S2
   switching working.
2. **Owner default:** nullable `default_failover_profile_id` in owner
   preferences (default: `null` = **Off**).
3. **Folder default:** additive sparse key `DefaultKey::FailoverProfileId` in
   `components/store/src/session_folders/defaults.rs` (`missing` = inherit
   parent/owner default, `null` = explicit **Off**, `fp-…` = profile). Preserved
   opaquely by older readers via `parse_stored` / `stored_json`.
4. **Per-session setting:** `failover_profile_id` (`inherit` \| `off` \| `fp-…`)
   plus `pinned: bool` (one-tap freeze on current agent without discarding the
   session's profile).

If the session's starting Agent is not in `profile.candidates`, that starting
Agent acts as implicit primary (rank 0) and `profile.candidates` are its ordered
fallbacks. If it is already in `profile.candidates`, its index defines priority
order.

### Failure classification and handling matrix

Matrix classifies failures strictly from structured runtime, account-control and
usage evidence — never from free-form model prose.

| Failure kind | Structured recognition | Effect certainty | Automatic action | Left to a person |
| --- | --- | --- | --- | --- |
| **1. Pre-dispatch quota hold / exhaustion** | Active `QuotaHolds` on `(account, quota_group)` (`req-a8k4mg`), OR cached usage shows `usedPercent >= 100` / Codex `ordinaryUsageAllowed == false` / `rateLimitReachedType != null` / `spendControlReached == true` / DeepSeek `isAvailable == false` (fresh or `resets_at > now`), OR `conserve_headroom` crossed on fresh cache | Provably unsent (prompt still in durable queue before `MayHaveSent`) | Switch automatically to next qualifying candidate, then dispatch the queued prompt **once** on the new agent. | Manual pick or waiting if no candidate qualifies. |
| **2. Turn-level quota / rate-limit refusal** | `antigravity_backend_refusal:rate_limited`, Claude `BackoffVerdict::Hopeless` (`status == 429`) or ACP `-32003`, normalized Codex/Pi `429` / `usage_limit_reached` | **Split:** (a) proven zero-dispatch (`not_dispatched`, non-Claude) vs (b) post-`MayHaveSent` (any Claude turn, or any turn after handoff/tool/output) | Immediately record quota hold on `(account, group)` (whole account for Claude). For (a), keep prompt in queue and switch before dispatching once. For (b), **never auto-replay the failed prompt**: end turn, park failed prompt as a one-tap recovery draft, pause auto-drain until confirmed if partial effects occurred, and switch the dormant session so subsequent confirmed/new turns run on the fallback. | Confirming or retrying any prompt whose turn ended after handoff/partial work (always for Claude). |
| **3. Transient overload / 5xx / network blip** | `provider-overloaded` (Codex `serverOverloaded`), Anthropic `529 overloaded_error`, HTTP `500/502/503/504`, `antigravity_step_failed` network/5xx | Bounded in-turn worker retries stay as today | **Do not switch on one transient error.** Increment sliding-window failure counter per `(account, provider, group)`. After **3 consecutive turn failures within 10 min** (0 successes between them), open circuit breaker (5 min cooldown, doubling to 30 min) and switch at next dormant boundary. | Resuming a turn interrupted after partial tool execution. |
| **4. Context window exceeded** | `error_rules` `provider-context-limit` (`maximum context length`, `prompt is too long`, `context_length_exceeded`) | Turn rejected, worker alive | **Do not cross-switch Providers by default.** Prompt the owner to run `/compact` or Context Rollover (`context_rollover.rs`) on the current Provider (see Technical Open Question T4). | Approving compaction/rollover or manually switching to a 1M-context Agent. |
| **5. Auth expired / needs re-auth** | ACP `-32000` (`auth_required`), `isAuthStepFailure` (`401`/`403` auth), collector `authentication_required`, credential state `needs_reauth` | Pre-dispatch or turn start (no new login attempted) | Mark Account `needs_reauth` (never start auto-login or refresh loops). Switch dormant session to next healthy candidate on a **different** Account. | Re-authenticating the expired Account in Settings → Accounts. |
| **6. Account unavailable (`VerificationRequired`, `LocationUnsupported`, `Suspended`)** | `AccountState` in `account_controls` | Account parked or stopped | Keep bad Account fenced/stopped. Automatically switch dormant session to a healthy candidate on a **different** Account. | Verifying or recovering the affected Account. |
| **7. Owner `Blocked` kill switch or `PolicyViolation` (`NeedsAttention`)** | `AccountState::Blocked` or `AccountState::NeedsAttention` (`antigravity_policy_violation:*`) | Safety stop | **Hard stop — never auto-switch.** Transition to `PausedHumanRequired`. Silently routing around an emergency kill switch or tool-gate escape is unsafe. | Reviewing the incident, clearing/unblocking or manually switching. |
| **8. Placement / Machine / Floor unavailable** | Runtime Machine offline, `egress_facts` expired (>90 s), `PlacementFloor` / `SafetyFloor` denial, `retain_split_binding` incompatibility | Pre-dispatch | Skip candidate without relaxing any floor or moving Claude off OVH. If another candidate is eligible on the same compatible placement, switch to it. If the workspace Machine is offline, park. | Restoring Machine connectivity, host floor files, or Forking to another Machine. |
| **9. Uncertain delivery / uncertain effect / mid-turn crash** | `MayHaveSent` without receipt, `AbandonedUnknown` (`req-ab5303`), `session_delivery_hold`, pending `uncertain_effect_ack`, `Status::Interrupted` / `Crashed` with prior activity | Effect outcome unknown | **Hard stop — never auto-switch and never replay** (`req-e1000a`, `req-hs7a03`, `req-v2a106`). Enter `PausedHumanRequired`. | Inspecting git/worktree/receipts, acknowledging outcome, then resuming or switching manually. |
| **10. Model refusal / local input rejection** | `StopReason::Refusal`, `antigravity_prompt_rejected:image_answer`, non-recoverable `400 INVALID_ARGUMENT` | Prompt-specific | **Do not auto-switch.** Leave turn error visible to the user. | Rewording input or manually choosing another model. |
| **11. All candidates exhausted / ineligible** | Every candidate in `profile.candidates` rejected by gates or holds | Pre-dispatch | Transition to `ParkedAllExhausted`; record per-candidate skip reasons and `earliest_reset_at_ms`; arm **one** durable `Wake` at `earliest_reset_at_ms` (if ≤ 8 days and queue unpaused). Zero synthetic probes; wake only re-evaluates expired holds and dispatches through normal gates. | Wait for reset, switch manually to an unlisted/lower-tier Agent, or spend a reset credit. |

### Capability-similar model selection

Because `models/catalog.json` benchmark tiers are frequently provisional or
undecided (`models/report.md`), similarity uses a deterministic two-source
**Capability Band** (integer 1–4) stored in versioned data — never hardcoded in
Rust:

1. Use `models/catalog.json` tier when decided (`flagship = 4`, `strong = 3`,
   `workhorse = 2`, `value = 1`);
2. Otherwise use an explicit curated `capability_bands` table in
   `models/routing.json` (audited by `score.ts --audit` alongside
   `models/models.json` so every runnable preset has a band; unmapped presets
   resolve to `unknown` and fail closed under `same_tier`).

Illustrative current mapping on `b6a9099b2`:
- **Band 4 (`flagship`)**: `gpt-6.3-astra:high/xhigh/max`,
  `claude-opus-5-6:high/max`, `claude-fable-5-2:high/max`,
  `gemini-4-neon:xhigh`
- **Band 3 (`strong`)**: `gpt-6.3-astra:medium`, `claude-opus-5-6:default`,
  `gemini-4-neon:high`, `gpt-6.2-sol:high/max`, `grok-4.7:xhigh`
- **Band 2 (`workhorse`)**: `claude-sonnet-5-6:medium/xhigh`,
  `gemini-helium:high/xhigh`, `deepseek-v4.1-flash:max`, `gpt-6.3-astra:low`
- **Band 1 (`value`)**: `claude-haiku-5-5:low`, `gemini-4-hydrogen:high`,
  `gpt-6-luna:max`

#### Ordered selection pipeline (`select_fallback`)

For each candidate Agent in `profile.candidates` (excluding the currently
exhausted binding):

1. **Authority & safety floors:** owner matches; Agent not archived; passes
   `PlacementFloor` (Guard A AND Guard B) and `SafetyFloor` (`req-v2a102`);
   Claude eligible only because explicitly listed in `candidates` and on OVH;
   paid API eligible only because explicitly listed and within spend limits
   (`req-v2a107`); never auto-upgrades from an ungated session into a gated tier
   (`claude-fable-*`, `gpt-6.3-astra` above `high`; `chg-tn61bc` Invariant 5).
2. **Placement & execution compatibility:** candidate's runtime Machine is
   connected with fresh `egress_facts` (≤ 90 s where required) and equals
   `session.machine_id` (until Slice 5 adds cross-runtime-Machine same-workspace
   handoff). For Split sessions, `retain_split_binding` verifies `jsonrpc_v1` +
   keeper `executor_digest` (excluding `claude-deepseek`, `codex-deepseek`,
   `grok`). For first move to colocated Antigravity, worktree attestation must
   be supported (`req-sg1a08`).
3. **Health, quota and circuit breaker:** `AccountState == Ok`, OR
   `RateLimited` only on a *different* Antigravity quota group than
   `quota_group(candidate.model)` (`req-a8k4mg`); no active `QuotaHolds` on
   candidate's `(account, group)`; circuit breaker not `Open`; cached usage not
   exhausted (`usedPercent < 100`, or `< 95` under `conserve_headroom`, where
   stale/missing usage blocks proactive selection per `req-v2a107`, while
   `on_exhaustion` does not require polling an `Ok` candidate).
4. **Trait & capability-band filter:** if `.matrix/risk.toml` traits are present
   on the session, exclude candidates violating `models/agents/*.json` `avoid`
   facts (e.g. `security_topic_interruptions` on security traits). Apply
   `capability_floor` against current band `B_cur`:
   - `same_tier`: require `B_cand == B_cur` (and `B_cand != unknown`).
   - `allow_one_step_down`: admit `B_cand == B_cur` first, then
     `B_cand == B_cur - 1` (closest band wins; ties preserve owner list order).
   - `any_listed`: admit any band in strict owner list order (still refusing
     unapproved gated tiers).
5. **No qualifying candidate:** never pick an unlisted Agent, never relax a
   floor and never step below `capability_floor`. Park in `ParkedAllExhausted`
   with per-candidate skip reasons, `earliest_reset_at_ms`, and surface any
   healthy lower-tier listed candidate as a one-click **manual** option in UI.

**Placement note for Claude sessions (OVH Split):** Because S1/S2
`AdvanceSessionAgent` operates on one runtime Machine (`meta.machine_id`), a
`claude-code` session running Split on `ovh` (with its workspace keeper on
`hawk`) can immediately fail over in Slice 3 to another `jsonrpc_v1` Agent
admitted to run Split on `ovh` (reusing the exact `hawk` keeper via
`retain_split_binding`), without changing OVH's worker pin. Switching directly
from `ovh` Split to `hawk` Colocated (same workspace, different runtime Machine)
requires a dedicated placement-handoff protocol and is isolated to Slice 5.

### Carryover of session state and first-turn token cost

| Artifact | Carryover behavior across switch |
| --- | --- |
| **Conversation & transcript** | Same `session_id`, worktree, branch, files and full history (`req-sg1a09`). An `agent_switched` boundary marker separates segments; nothing is cleared. |
| **Fresh target (`resumesNative: false`)** | Starts a fresh native conversation. First prompt carries a deterministic, XML-escaped **Turn-0 Handoff Digest** (extending `src/session_context_digest.rs`, global post-serialization ceiling **≤ 10 KiB UTF-8**, ~2.5–3k tokens): switch reason (`from` → `to`, `before` seq), opening goal (≤ 1.2 KiB), last 3 user requests (≤ 2.4 KiB), previous agent's last reply (≤ 4 KiB), touched file paths (≤ 1 KiB), compact active-work summary (≤ 1 KiB), and on-demand `matrix_read` pointers (`sessions.search`, `sessions.history` up to `before`). |
| **Resumed switch-back (`resumesNative: true`)** | Reuses the retired `session_agents` row's `agent_session_id` (`req-sg1a03`) **only** when its prompt cache is still within `default_idle_minutes(provider)` (or `context_used < min_context_tokens`), attaching a small intervening-segment delta digest covering `[prev_switch_seq .. current_switch_seq)`. If the retired agent's cache has expired and its context is large, automatically rolls over to a fresh context (`resumesNative: false`) with the Turn-0 digest instead of paying a cold cache write. |
| **Session-owned background work (S3)** | Managed calls, peer watches, Matrix background commands, durable subagents, swarms, workflows and scheduled wakeups belong to `session_id` (`chg-0hf36e`) and **continue running undisturbed** across the switch. |
| **Provider-bound native work** | Native background tasks (`meta.background_tasks > 0`), pinned workers (`worker_pins != Some(0)`), native subagents inside the old CLI, and `native_fork_staging` **block** switching until finished — the old worker is never killed mid-task. |
| **Durable notices (S3)** | Unclaimed queued notices (`dispatch_started_at_ms IS NULL`) stay in the queue and deliver once to the new agent. Any in-flight notice dispatch attempt (`dispatch_started_at_ms IS NOT NULL`, unsettled echo) **blocks** switching until settled or fenced. |
| **Approvals** | Durable `managed_call_approvals` (`req-s3wk03`) are keyed by `parent_session_id` and survive intact; their `approval_notices` deliver once to whichever agent is active. Native tool permissions and elicitations exist only during an active turn and therefore block switching until answered. Restricted-model / paid-API approvals never carry over to a different target. |
| **Queue & drafts** | Queued prompts remain in FIFO order (`req-hd4k8w`), carrying into the new agent without loss or duplication. Manual `queue_paused` is preserved. `session_delivery_hold` and unresolved recovery drafts block switching. User drafts and scheduled drafts stay attached unchanged; active composer `editing` lock defers switching until released. |

#### First-turn token cost after a switch

- **Fresh cross-Provider switch:** 1 cold write of the new Provider's base
  system prompt + MCP tool manifest (~10–25k tokens depending on harness/MCP
  bindings) + Turn-0 Handoff Digest (≤ 10 KiB ≈ 2.5–3k tokens) + user prompt.
  Total first-turn uncached input is typically **~15–30k tokens** (versus
  150k–400k tokens if full history were replayed). Turn 2+ hits the new
  Provider's prompt cache normally.
- **Warm switch-back:** Existing native context reads from cache (~0.1× cost) +
  intervening delta digest (≤ 4–10 KiB ≈ 1–3k uncached tokens) + user prompt.
- **Cold switch-back:** Handled by rollover integration, preventing the
  80k–333k+ uncached cold-write spikes measured on Hawk
  (`components/store/src/context_rollover.rs:10-16`).
- Because every cross-Provider switch pays one ~15–30k-token cold startup,
  `return_policy = manual` by default and anti-flapping dwell limits protect
  against wasting quota on rapid back-and-forth cache rebuilds.

### State machine, crash recovery, anti-flapping, marker and switch-back

#### Per-session actor state machine (`failover:<session_id>`)

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> WaitingDormancy: trigger + candidate selected
    Idle --> ParkedAllExhausted: all candidates ineligible/held
    Idle --> PausedHumanRequired: uncertain effect / block / policy violation / flap cap

    WaitingDormancy --> Advancing: worker dormant + S2 reservation held
    WaitingDormancy --> Idle: dormancy timeout or user cancelled/pinned

    Advancing --> Switched: S1/S2 advance committed (op_id)
    Advancing --> Idle: Machine pre-effect abort tombstone
    Advancing --> PausedHumanRequired: unrecoverable advance error

    Switched --> WaitingDormancy: fallback exhausted or auto_when_recovered eligible
    Switched --> ParkedAllExhausted: fallback exhausted and none left
    Switched --> Idle: owner manual switch back or failover off
    Switched --> PausedHumanRequired: flap cap exceeded or uncertain effect

    ParkedAllExhausted --> Idle: durable Wake or quota/usage change or owner action
    PausedHumanRequired --> Idle: explicit owner Resume / Reset / Manual Switch
```

#### Crash points and at-most-once rules

Every switch uses a deterministic operation ID
`failover-<session_id>-<switch_seq>` committed in K1 (`req-ab5302`) before any
effect runs:

| Crash point | Durable state on reopen | Recovery action (at-most-once guarantee) |
| --- | --- | --- |
| 1. Before K1 commit of `WaitingDormancy` / `Advancing` | Triggering prompt still in durable queue (`req-hd4k8w`) | Next queue scan re-evaluates cleanly; zero sends occurred. |
| 2. After K1 `Advancing(op_id)`, before S1 `plan_agent_advance` | Actor in `Advancing(op_id)`; no S1 row | Actor re-issues `SwitchSessionAgent(op_id)` idempotently; prompt stays queued. |
| 3. During S1 `planned` / `stop_requested` / `machine_advanced` | S1 `session_agent_advances` row + `restore_agent_advance_reservations` fence (`req-sg1a07`) | `AgentAdvanceDriver::drive(session, op_id, Resume)` drives forward to `committed` or aborts only on Machine abort tombstone. Queue drain and launches stay fenced until resolved. |
| 4. After S1 `committed`, before actor settles `Switched` | S1 row is `committed`; `agent_switched` marker already written | `drive(..., Resume)` returns `Committed` idempotently (no duplicate marker); actor records `Switched`, releases reservation; queue drain dispatches the queued prompt **once** with `Carrier` CAS digest (`session_context::claim_carrier`). |
| 5. After prompt handoff (`MayHaveSent`) on new agent | Prompt in `in_flight` / K2 `MayHaveSent` (`req-ab5303`) | Owned strictly by turn-recovery / `AbandonedUnknown`; failover never replays or switches. |
| 6. While `ParkedAllExhausted` with armed `Wake` | Ledger `Wake` with stable `matrix.wake.<epoch>.<entry>` (`req-ab5309`) | Wake fires once after restart into `failover:<session_id>`, re-evaluates holds without synthetic probes, and resumes through normal account gates. |

#### Anti-flapping limits

- **Session switch intensity cap (OTP `MaxR`/`MaxT`):** at most **3 automatic
  switches in 30 minutes** and **5 automatic switches in 2 hours** per session.
  Breaching either transitions to `PausedHumanRequired { reason: "switch_limit_reached" }`.
  Manual owner switches reset the counter.
- **Per-candidate holds & transient circuit breaker:** quota refusals bench
  `(account, quota_group)` until `reset_ms` (fallback `DEFAULT_RATE_LIMIT_MS = 1h`,
  `req-a8k4mg`). Transient errors trip `Open` after **3 consecutive turn
  failures in 10 minutes** (cooldown 5 min, exponential backoff to 30 min on
  failed half-open probe, cleared on first normal turn completion).
- **Return hysteresis (`auto_when_recovered` only):** returning from fallback B
  to higher-priority primary A requires: (a) A's hold/circuit cleared AND fresh
  remaining headroom ≥ 15% (10-point hysteresis above the 5% `conserve_headroom`
  threshold) or hold expired for ≥ 5 min, (b) minimum dwell on B of ≥ 1
  completed turn AND ≥ 5 minutes (unless B itself exhausted), and (c) dormant
  session within switch intensity cap.
- **Pinning:** clicking **Pin here** sets `pinned = true` (one-way until
  unpinned), suppressing all automatic switches and returns.

#### Transcript marker (`agent_switched`) and switch-back

Extend S1's existing `agent_switched` update (`advance.rs:176`, `req-sg1a09`)
with **additive optional fields** only (100% rollback-safe for S1 readers):
- Existing S1 fields: `sessionUpdate: "agent_switched"`, `at`, `before`,
  `fromAgent`, `toAgent`, `provider`, `providerAccountId`, `resumesNative`.
- Additive fields: `initiator` (`"owner"` \| `"auto_failover"` \|
  `"auto_return"`), `reasonCode` (closed enum: `quota_exhausted`,
  `quota_headroom`, `provider_degraded`, `auth_expired`, `account_unavailable`,
  `primary_recovered`, `owner_manual`), `fromAgentId`, `toAgentId`, `fromLabel`,
  `toLabel`, `failoverOpId`, `digestBytes`.

**Manual switch back** is always available in one click (even when pinned or
`sessions.auto_failover` is off). It invokes S2 `SwitchSessionAgent` targeting
the retired primary `session_agents` row (`ON CONFLICT DO UPDATE WHERE
state = 'retired'`, `req-sg1a03`).

### UI experience (Desktop and Phone — description only)

- **Healthy on primary:** subtle badge/tooltip on the active Agent chip showing
  the active Failover Profile name (or a lock icon when pinned). No banner.
- **Switched to fallback (Desktop):** compact status bar under the session
  header:
  `Switched to Antigravity · Gemini 4 Neon (from Codex · Astra — quota exhausted until 15:00)`
  with inline actions **[Switch back]** (or reset countdown), **[Pin here]**,
  and **[Failover settings]**.
- **Switched to fallback (Phone):** single-line pill above the composer
  (`Fallback: Gemini Neon · Codex resets 15:00`); tapping opens a bottom sheet
  with full reason, candidate status list, **[Switch back]**, **[Pin here]**,
  and **[Turn off failover]**.
- **Parked — all candidates unavailable:** amber banner on both desktop and
  phone naming the earliest reset time, expandable per-candidate skip reasons,
  **[Wait for reset]**, and **[Switch manually…]** (surfacing any healthy
  lower-tier candidate if `same_tier` held it back).
- **Human action required:** warning banner for uncertain turn / policy
  violation / owner block / switch-limit reached, with **[Inspect & continue]**
  or **[Reset failover]**. Never silently retries.
- **Transcript divider:** extends S1's `agent_switched` boundary line with plain
  reason + digest size (`Auto-switched: Codex (Astra Medium) → Antigravity
  (Gemini 4 Neon) · Quota exhausted · Digest 2.1 KB`) and a collapsed details
  drawer.
- **Configuration screens:** **Settings → Failover Profiles** (create/edit
  ordered Agent list with inline warning chips when adding a Claude or paid-API
  Agent; owner default selector); **Folder Settings** (`Failover` inherit / off
  / profile dropdown); **New Session** and **Session Settings** (`Failover`
  selector + `Pin current agent` toggle). Push notifications fire only when a
  session parks (`ParkedAllExhausted` / `PausedHumanRequired`), not on routine
  successful switches.

## Migration / Compatibility

### Prerequisites from S3, S2 and Hub sunset (plain statement)

- **S3 (`chg-0hf36e`) is required before automatic cross-Provider switching
  (Slice 2):** without durable `peer_notices`, `approval_notices`, durable
  `managed_call_approvals`, admission locks and the `session_work` view, a
  switch cannot uphold Fixed Rule 2 for running background work and notices.
- **S2 (manual in-place switch from `chg-y04py9`) is required before Slice 2:**
  S2 supplies the production `SwitchSessionAgent` Controller path (idle worker
  hibernation, agent-scoped cache reset, Turn-0 digest wiring, and relaxing
  S1's `state.queue.is_empty()` check to freeze and retain unclaimed queued
  rows under the advance reservation).
- **Hub Sunset Stage 1 (`chg-n24pzc` Rust actor slots in `home.sqlite3`) is
  required before Slice 2** so `failover:<session_id>` persists solely on the
  ledger with zero new fields in `HubInner`. Before Stage 7 moves sessions to
  actors, `failover:<session_id>` reads session state through a narrow trait
  adapter; after Stage 7 it talks directly to `session:<id>` without changing
  `components/failover-rules`.
- **Hub Sunset Stage 4 (`matrix/claude-safety`) and P2/P3 (`chg-qrmhf1`) are
  required before Slice 3** (enabling Claude as source or opt-in target).
- **Slice 1 needs NONE of S3, S2 or Hub Sunset** and ships immediately on
  `main` (`b6a9099b2`).

### Ship-alone implementation slices

| Slice | Ships alone & value delivered | Depends on | Files owned |
| --- | --- | --- | --- |
| **Slice 1 — Pure rules, normalized signals, capability bands, profiles & advisory mode** | **Useful by itself on `main`:** normalizes quota/overload/auth/context signals across all Providers (zero new Anthropic requests); adds `capability_bands` to `models/routing.json` + audit; ships pure `components/failover-rules` crate; adds person-only Failover Profiles + folder default key + session pin; shows a live one-click **"Recommended switch"** advisory banner and shadow decision logs when sessions park today. | None (`b6a9099b2`; parallel with S3, S2, Hub Sunset 1–6) | `components/failover-rules/**`, `models/routing.json`, `models/scripts/score.ts`, `components/store/src/session_folders/defaults.rs`, `components/store/src/store/preferences/**`, `components/server-accounts/src/server/provider_accounts/controls/**`, `components/server-runtime/src/server/failover/**`, `web/src/failover/**` |
| **Slice 2 — Ledger actor + automatic in-place switching for non-Claude Providers** | Ships full automatic pre-dispatch & dormant cross-Provider/cross-account switching on the same runtime Machine (`codex`, `antigravity`, `deepseek-harness`, `matrix-pi-{openai,gemini,deepseek}`), durable `failover:<session_id>` actor in `home.sqlite3`, additive `agent_switched` metadata, Turn-0 digest + active-work summary, `ParkedAllExhausted` wake, anti-flapping caps, manual Switch Back & Pin UI, and `sessions.auto_failover` kill switch. | Slice 1 + **S3 (`chg-0hf36e`)** + **S2 (in-place switch)** + **Hub Sunset Stage 1** | `components/server-runtime/src/actor_runtime/failover/**`, `components/server-runtime/src/server/failover/**`, `components/store/src/store/session_agents/advance.rs` (additive marker fields), `src/session_context_digest.rs` (active-work summary), `src/config/schema.rs` (`sessions.auto_failover`), `web/src/failover/**`, `web/src/contextBoundaries.ts` |
| **Slice 3 — Opt-in Claude participation + Claude safety gate** | Enables OVH Split Claude sessions to fail over away from Claude onto other OVH-split `jsonrpc_v1` Agents, and admits explicitly owner-listed Claude Agents as targets under full Guard A/B + OVH pin + zero-extra-traffic + 1-at-a-time concurrency + never-replay-uncertain rules. | Slice 2 + **Hub Sunset Stage 4** + **P2/P3 (`chg-qrmhf1`)** | `components/failover-rules/src/claude_guard.rs`, `components/server-runtime/src/server/failover/claude_safety_tests.rs`, `plugins/claude-code/` (read-only signal wiring only if needed; zero OVH worker change) |
| **Slice 4 — Auto-return (`auto_when_recovered`), proactive headroom (`conserve_headroom`) & warm/cold resume optimization** | Adds opt-in automatic switch-back with dwell & hysteresis, cache-only 95% proactive switch trigger, and cache-age check so warm retired agents resume with a delta digest while cold retired agents roll over cleanly. | Slice 2 (Slice 3 for Claude) | `components/failover-rules/src/return_policy.rs`, `components/server-runtime/src/server/failover/headroom.rs`, `src/session_context_digest.rs` (intervening-segment delta) |
| **Slice 5 — Cross-runtime-Machine same-workspace switching (OVH Split ↔ Hawk/Falcon Colocated)** | Extends S1/S2 placement handoff so a Hawk/Falcon workspace session on OVH Split `claude-code` can fail over in place to colocated `codex`/`antigravity` on Hawk/Falcon (and back if opted in) while preserving the worktree and session ID. | Slice 3 + **Hub Sunset Stages 7–8** | `components/wire/src/machine_protocol/session_agents.rs`, `components/machine/src/machine_broker/session_agents.rs`, `src/remote_runtime/session_agent_advance.rs`, `components/server-runtime/src/server/execution/sessions.rs` |
| **Slice 6 (Optional / Deferred) — Non-blocking failure advisor** | Invokes an existing read-only `analyst` managed call (non-Claude, skipped if no quota) to summarize repeated opaque non-quota failures after entering `PausedHumanRequired`. | Slice 2 + observed demand | `components/server-runtime/src/server/failover/advisor.rs` |

### Rollback safety

- All additions (`FailoverProfileId` folder key, `failover` preference scope,
  optional `agent_switched` fields, `failover:<session_id>` ledger actor) are
  strictly additive.
- Setting `sessions.auto_failover = false` immediately disables automatic
  switching with zero state repair; already-switched sessions remain ordinary
  S1/S2 multi-agent sessions readable by older releases above the S1/ledger
  floor.

## Delta

### ADDED req-ap5w01: Deterministic failover rules decide all switches without model quota

Automatic Provider switching is governed by a pure, I/O-free Rust rule crate
(`components/failover-rules`) executed by a durable `failover:<session_id>`
actor in `home.sqlite3`, adding no business state to `src/core` (`HubInner`).
Switching, candidate selection, circuit breaking, parking and reset-wake arming
consume zero LLM tokens and issue zero Provider RPCs, so the mechanism continues
operating deterministically when every model and Provider is out of quota. Any
future model-backed diagnostic helper runs strictly outside the switch critical
path, holds no switching authority, and skips cleanly when no advisory model has
quota.

- Verified-by: manual:planned for Slice 1/2 — unit and property suite in `components/failover-rules` plus dependency ratchet proving zero tokio/SQL/network/Hub imports and deterministic all-exhausted parking

### ADDED req-ap5w02: Owner-configured Failover Profiles are person-only and opt-in

Failover Profiles (`fp-<6-char>`) define an ordered list of up to 8 owner-owned
Agents, `capability_floor` (`same_tier` | `allow_one_step_down` | `any_listed`),
`trigger` (`on_exhaustion` | `conserve_headroom`) and `return_policy` (`manual`
| `auto_when_recovered`), defaulting to Off everywhere until configured at owner
default, sparse Folder default (`DefaultKey::FailoverProfileId`) or per-session
scope. Creating, editing or deleting Failover Profiles is person-only at both
HTTP and MCP boundaries (`owner_only_preference` per `req-a8k4mc`); AI callers
may only read state and narrow their own session (`pinned: true` or `off`). A
live Service kill switch (`sessions.auto_failover`) disables all automatic
switching immediately without affecting manual switching.

- Verified-by: manual:planned for Slice 1/2 — caller-matrix tests rejecting agent writes to Failover Profiles, folder sparse-inheritance tests, and live kill-switch toggle tests

### ADDED req-ap5w03: Claude accounts stay protected and strictly opt-in

Official Claude (`claude-code` and `matrix-pi-anthropic`) is never selected as
an automatic failover target unless the owner explicitly lists that Claude Agent
in the session's Failover Profile, and always passes Guard A AND Guard B
(`req-v2f001`), OVH host pin, `NoInet6Sockets`, `StaticIpv4`, `NativePassthrough`
and `NativeOwned` (`req-v2a102`, `req-ev1a05`). Automatic failover emits zero
additional background polls, probes or keepalives to Anthropic, never increases
per-account concurrency or emits prompt bursts, holds Claude rate limits
account-wide, and never auto-replays an uncertain Claude prompt. Paid API-key
Agents likewise require explicit inclusion in `profile.candidates`.

- Verified-by: manual:planned for Slice 1/3 — fake-OVH Claude safety suite comparing `PassthroughBaseline`, OVH desired set, command count and refusal of unlisted Claude/paid-API targets

### ADDED req-ap5w04: Structured failure classification separates auto-switchable faults from human-only holds

Failure signals across Antigravity, Codex, Claude Code, Matrix-Pi, DeepSeek and
Grok normalize into closed structured classifications (never parsing free-form
model prose). Pre-dispatch quota holds/exhaustion, expired auth (`needs_reauth`)
and account-level `VerificationRequired`/`LocationUnsupported`/`Suspended` may
trigger an automatic switch to another eligible Account/Agent. Transient
overload/5xx errors trigger switching only after tripping a per-candidate
sliding-window circuit breaker (3 consecutive failures in 10 minutes). Owner
`Blocked` kill switches, `PolicyViolation` (`NeedsAttention`), uncertain prompt
delivery or tool effects (`MayHaveSent`, `AbandonedUnknown`,
`session_delivery_hold`, `uncertain_effect_ack`), model refusals, bad inputs and
context-window limits never trigger automatic Provider switching and stay with a
person.

- Verified-by: manual:planned for Slice 1/2 — recorded provider fixture matrix covering every failure kind across all Providers

### ADDED req-ap5w05: Capability-similar selection enforces floors and fails closed

Candidate selection evaluates `profile.candidates` in owner order through hard
safety/placement/execution floors, health/hold/circuit checks, trait exclusions
and Capability Bands (1–4 from `models/catalog.json` or audited
`models/routing.json`, never silently upgrading into gated tiers such as Fable
or Astra above `high`). Under `same_tier` only an equal known band qualifies;
under `allow_one_step_down` equal band precedes one band lower; unmapped models
fail closed. When no candidate qualifies, Matrix never chooses an unlisted
Provider or relaxes any floor: it parks in `ParkedAllExhausted` with
per-candidate skip reasons, earliest reset time and at most one bounded durable
`Wake`.

- Verified-by: manual:planned for Slice 1/2 — deterministic selection & `score.ts --audit` tests proving band coverage, gated-tier refusal and all-exhausted parking

### ADDED req-ap5w06: Switches occur only while dormant, preserve session work and stay at-most-once across crashes

Automatic in-place switching applies only to owner-interactive sessions while
dormant (no live turn, permission/elicitation, open notice dispatch attempt,
native background task, unknown worker pin, delivery hold or active composer
edit). Session-owned work (S3 managed calls, background commands, durable
subagents, swarms, workflows, peer watches, durable approvals, unclaimed queued
prompts/notices and drafts) carries over intact on the same `session_id` and
worktree. Each switch uses a deterministic K1 `op_id` driving S2/S1 recoverable
`AdvanceSessionAgent` (`req-sg1a07`) and attaches a bounded Turn-0 Handoff
Digest (≤ 10 KiB UTF-8, or intervening-segment delta when warm-resuming a
retired agent) via durable `Carrier` CAS, guaranteeing zero lost or duplicated
prompts or notices across crashes at any step.

- Verified-by: manual:planned for Slice 2/4 — crash-injection tests at all 6 crash points plus concurrent S3 work and notice delivery tests

### ADDED req-ap5w07: Anti-flapping bounds, transcript markers and manual switch-back keep sessions predictable

Per-session automatic switching is capped at 3 switches per 30 minutes and 5 per
2 hours (breaching enters `PausedHumanRequired` until human reset). Default
`return_policy` is `manual`; opt-in `auto_when_recovered` requires hold expiry
plus headroom/time hysteresis and minimum dwell (≥ 1 turn and ≥ 5 minutes). Every
switch writes S1's `agent_switched` marker (`req-sg1a09`) with additive optional
metadata (`initiator`, `reasonCode`, labels, `failoverOpId`, `digestBytes`). The
owner can pin any session (`pinned: true`) or manually switch back to a retired
agent in one click at any time.

- Verified-by: manual:planned for Slice 2/4 — randomized sequence property tests proving loop/flap freedom, hysteresis enforcement, additive marker compatibility and manual switch-back

### ADDED req-ap5w08: Desktop and mobile UI expose switch state, reasons and controls clearly

Clients show active Failover Profile and pin state on the Agent chip, a
non-blocking fallback banner (Desktop header strip; Phone pill + bottom sheet)
with Switch Back / Pin / Settings actions, an expandable `agent_switched`
transcript divider, and explicit parked/human-required banners listing
per-candidate skip reasons and manual switch options. Push notifications emit
only when automatic failover parks or requires human intervention.

- Verified-by: manual:planned for Slice 1/2 — desktop and mobile component tests covering primary, switched, parked, human-required and profile-editor Claude/paid-API warning states

## Verification

### Planned verification suite (stage 2 implementation)

1. **Pure rules & property tests (`components/failover-rules`):** table-driven
   tests over all 11 failure kinds × effect certainty; capability-band matching,
   gated-tier refusal and tie-breaking; `MaxR`/`MaxT` intensity cap, circuit
   breaker `Closed → Open → Half-Open`, return hysteresis and manual pin;
   randomized event-sequence fuzzing proving zero flapping, zero unlisted target
   selection and deterministic all-exhausted parking with zero model calls.
2. **Provider signal fixtures:** recorded fixtures for Antigravity (`evidence.mjs`
   `429`/refusals/`step_failed`/`not_dispatched`), Claude Code (`api_error` 429
   `Hopeless`, `-32003`, `_claude/rateLimit`), Codex (`serverOverloaded`, rate
   limit + `account/rateLimits/read`), Matrix-Pi (`_meta.quota.rate_limit` 429),
   DeepSeek (`isAvailable: false`) and Grok (`creditUsagePercent`).
3. **Crash & at-most-once integration tests:** kill/restart Controller at every
   one of the 6 crash points in the table above with queued prompts, drafts and
   active S3 managed calls, background commands, subagents, swarms, peer watches
   and durable approvals; assert zero dropped/duplicated prompts or notices,
   single `agent_switched` marker and single `Carrier` digest attachment.
4. **Claude safety gate (zero live Anthropic traffic):** fake OVH Machine test
   asserting unchanged `PassthroughBaseline`, unchanged OVH desired set, zero
   added polls/probes/keepalives across failures/wakes/restarts, refusal of
   unlisted Claude targets, refusal of uncertain Claude turn replay, and
   independent Hawk/Falcon local `machine-floor.toml` denial.
5. **UI & structure checks:** Desktop/Phone rendering tests, `score.ts --audit`
   for `capability_bands`, dependency check forbidding tokio/SQL/Hub in
   `components/failover-rules`, `just check-compact`, and rollback check with an
   older reader opening a session carrying additive `agent_switched` metadata.

- Verified-by: check:docs-index-check
- Verified-by: manual:stage 1 research & specification verified with `vasco spec check --base=origin/main --strict` (zero errors, zero new warnings) and `just docs-index-check`

## Open Questions

### Technical questions for the second model

1. **T1 — Same-account Antigravity quota-group switch (`claude_gpt` ↔ `gemini`):**
   Should switching between two quota groups on the same Antigravity account
   also go through S2 `AdvanceSessionAgent` (uniform transcript segments,
   telemetry attribution and `resumesNative` handling) or use a lighter in-agent
   model config change that skips S2?
   *Recommendation:* Unify on S2 `AdvanceSessionAgent` (with `resumesNative: true`
   when warm) so `session_agents`, turn-cache attribution (`req-sg1a09`) and
   markers stay one mechanism; only consider a lightweight config switch if S2
   is delayed significantly.
2. **T2 — Turn-level 429 prompt handling for non-Claude Providers:**
   When a turn ends with 429 *after* `MayHaveSent`, should auto-failover ever
   auto-move that prompt onto the fallback agent if a non-Claude adapter attests
   zero backend dispatches / zero tool calls, or should **every** post-handoff
   429 require 1-tap human confirmation for that prompt (auto-switching only for
   pre-dispatch holds and subsequent prompts)?
   *Recommendation:* Auto-forward **only** on pre-dispatch holds or signed
   `not_dispatched` evidence (such as `antigravity_prompt_rejected`); require
   1-tap confirmation on every post-`MayHaveSent` failure so at-most-once rules
   have no adapter-specific gray zone.
3. **T3 — Relaxing S1's `queue.is_empty()` check in S2:**
   S1 `reserve_agent_advance` (`src/core/session_agent_advance.rs:64`) currently
   requires an empty queue, whereas pre-dispatch failover triggers precisely when
   a prompt or unclaimed notice is queued. Should S2 freeze queue drain and
   queue edits under the advance reservation while retaining unclaimed rows in
   place?
   *Recommendation:* Yes — keep unclaimed queued rows and unclaimed durable
   notices in place while fencing drain/edits under the advance reservation, and
   still refuse if any row is `dispatch_pending`, `in_flight` or has a claimed
   notice attempt.
4. **T4 — Context-window exceeded (`provider-context-limit`):**
   Should `provider-context-limit` stay strictly in-provider (suggest `/compact`
   or Context Rollover), or allow automatic switch to a listed candidate whose
   `models/models.json` `context_window` is strictly larger?
   *Recommendation:* Keep in-provider compaction/rollover as default because
   several `models/models.json` entries still have `context_window: null` and
   switching Providers rebuilds prompt cache; revisit once all curated models
   have verified `context_window` values.
5. **T5 — OVH Split fallback vs Slice 5 Cross-Runtime-Machine handoff:**
   For a Hawk-workspace session running `claude-code` Split on OVH, is failing
   over in Slice 3 to an already-installed OVH-split `codex`/`antigravity` Agent
   (keeping `meta.machine_id == "ovh"` and the existing Hawk keeper) the right
   interim path, or should Slice 5 (OVH Split ↔ Hawk Colocated handoff) precede
   Claude failover?
   *Recommendation:* Use OVH-split fallback in Slice 3 only for Providers
   already admitted on OVH without changing OVH's desired package set, then build
   Slice 5 after Hub Sunset Stages 7–8.
6. **T6 — Actor boundary before Hub Sunset Stage 7:**
   Should `failover:<session_id>` run as its own ledger actor in `home.sqlite3`
   in Slice 2 (reading Hub state via a thin trait adapter before Stage 7 and
   `session:<id>` after Stage 7), or fold directly into `session:<id>` once
   Stage 7 lands?
   *Recommendation:* Keep rules in `components/failover-rules` and run a
   dedicated `failover:<session_id>` actor in Slice 2; if Stage 7 finishes
   first, `session:<id>` can call the exact same pure crate with zero rewrite.

### Product choices for the owner

1. **P1 — Product name:** Call it **Failover Profile** (UI: **Failover**), or
   a single-word noun like **Guardian** / **Steward**?
   *Recommendation:* **Failover Profile** (UI: **Failover**) — plain English,
   no clash with `Supervisor` or `Super-agent`, avoids implying an extra LLM.
2. **P2 — Default for new and existing sessions:** Default to **Off** until the
   owner assigns a profile (globally, per folder or per session), or enable a
   default non-Claude profile automatically?
   *Recommendation:* **Off by default** — zero surprise switches; owner assigns
   a profile once at owner or folder level.
3. **P3 — Claude participation (Fixed Rule 1):**
   (a) May a Claude session automatically fail over *away* from Claude when
   Claude runs out of quota? *Recommendation:* **Yes** (Slice 3, after Claude
   safety check — reduces Anthropic traffic).
   (b) May a non-Claude session automatically fail over *onto* Claude when the
   owner explicitly puts a Claude Agent in a profile? *Recommendation:* **Opt-in
   only with explicit warning chip**, never by default.
4. **P4 — Paid API keys as automatic targets:** Require an explicit per-profile
   warning/confirmation chip when adding any `billing == "api"` Agent (such as
   `matrix-pi-openai` or `deepseek-harness`)?
   *Recommendation:* **Yes**, matching `chg-m084ea` `req-v2a106`.
5. **P5 — Default `capability_floor`:** Default to **`same_tier`** (park and
   offer one-click manual switch to lower-tier candidates) or
   **`allow_one_step_down`** (step down automatically, e.g. Neon High → Helium /
   DeepSeek)?
   *Recommendation:* **`same_tier`** by default so hard tasks never silently
   drop quality, with `allow_one_step_down` selectable per profile.
6. **P6 — Default `return_policy`:** Stay on the fallback until manual **Switch
   back** (`manual`), or return automatically once the primary recovers
   (`auto_when_recovered`)?
   *Recommendation:* **`manual`** by default to preserve warm prompt cache and
   avoid mid-task style shifts, with `auto_when_recovered` opt-in per profile.
7. **P7 — Proactive headroom trigger (`conserve_headroom`):** Start with
   hard-exhaustion switching (`on_exhaustion`) in Slice 2 and add cache-only
   95% proactive switching in Slice 4, or require proactive switching in Slice 2?
   *Recommendation:* Ship **`on_exhaustion`** first in Slice 2, then
   **`conserve_headroom`** in Slice 4.
8. **P8 — Optional model-backed failure advisor (Slice 6):** Keep automatic
   switching 100% deterministic, or also plan an optional model-backed advisor
   for repeated opaque non-quota failures?
   *Recommendation:* **Defer** Slice 6 until real usage shows a need beyond
   deterministic rules and the Turn-0 digest.
