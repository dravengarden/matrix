# General optional session supervisor (Session Steward) and automatic provider switching

## Context

Matrix sessions run long-lived coding and delegation tasks across multiple
Providers, Accounts, Machines and worktrees. When something goes wrong today —
quota exhaustion, a dead worker, a full context window, an orphaned background
job, a stalled delegated child or an agent that stops after one batch — the
response is scattered across eleven separate partial mechanisms (`goal mode`,
`superagent`, `peer_watches`/reminders, `account_controls`, `crashed_drain`,
`context_rollover`, `hub_wakeup`, `automations`, `Swarm`, `workflows` and
manual owner intervention). Meanwhile, a session still cannot switch Providers
in place on `main` (`b6a9099b2`): hitting a quota limit parks the queue
(`chg-dn35k8` Decision 19) and forces creating a new session via Replace /
Continue in new agent.

The owner widened the original automatic-switching request into a general
design:

> I see the supervisor as a general mechanism. A session's supervisor is
> optional. When delegating, should the thing we delegate to be the
> supervisor? Used-up quota is only one of the cases; more will be added
> later. So think carefully through all kinds of cases.

This specification designs that **general, optional session supervisor** —
named **Session Steward** to avoid clashing with Matrix's process **Supervisor**
(`src/supervisor.rs`, `docs/architecture/03-supervisor.md`) and the legacy
**Super-agent** (`src/core/hub_superagent.rs`) — with **automatic Provider
switching** as its first shipped case.

### Codebase foundations and constraints (`main` `b6a9099b2`)

1. **Session agents (`specs/architecture/session-agents.md`, `chg-y04py9`,
   `chg-0hf36e`).** Phase S1 has shipped: `session_agents`,
   `session_agent_segments`, `session_agent_advances`, Machine protocol 73 +
   Direct era fence, `AgentAdvanceDriver`
   (`src/remote_runtime/session_agent_advance.rs`), split-binding retention
   (`retain_split_binding`), colocated attestation and the additive
   `agent_switched` transcript marker (`req-sg1a09`). Phase S3 (`chg-0hf36e`:
   `session_work`, admission locks, durable `managed_call_approvals`, durable
   `peer_notices` and `approval_notices`) is specified, not built. Phase S2
   (in-place switch, dormancy hibernation, agent-scoped cache reset, Turn-0
   digest, relaxing queue emptiness for unclaimed rows) is not built. S1's
   `AdvanceSessionAgent` advances on one `meta.machine_id` (runtime Machine).
2. **Quota holds and account controls (`req-a8k4mg`, `req-p8v4km`,
   `req-y20001`).** Per-group `QuotaHolds`
   (`components/store/src/account_controls/quota_hold.rs`,
   `components/server-accounts/src/server/provider_accounts/controls/quota.rs`)
   govern dispatch and replicate to the `quota-hold` actor in `home.sqlite3`.
   Today `turn_end_listener` (`controls/reconcile.rs:58`) only observes
   `named_only` Providers (`antigravity`), leaving Codex, Claude Code,
   Matrix-Pi, Grok and DeepSeek turn failures outside shared holds.
3. **Agents, model facts and placement (`chg-dn35k8`, `chg-9vwvqw`,
   `chg-tn61bc`, `chg-m084ea`, `chg-qrmhf1`).** Owner-named **Agents** bind
   `{runtime, backend, account, model, effort, policy}`. `models/models.json`
   holds verified facts; `models/routing.json` holds curated routing rows;
   `models/catalog.json` currently has empty automated `tiers`
   (`models/report.md`). Official Claude (`claude-code`, `matrix-pi-anthropic`)
   is pinned exclusively to OVH with `NoInet6Sockets`, `StaticIpv4`,
   `NativePassthrough` and `NativeOwned` (`req-v2f001`, `req-v2a102`,
   `req-ev1a05`).
4. **Hub sunset and Actor ABI (`chg-zvd8v2`, `chg-n24pzc` on
   `origin/matrix/hub-sunset-plan`).** All business state is moving out of
   `src/core` (`HubInner`) into Rust actors and Packs committed via K1/K2/K3 in
   `home.sqlite3`. New logic must add **zero** fields to `HubInner` and
   **zero** new legacy main-Store tables: pure I/O-free Rust rules plus a
   durable ledger actor are required.
5. **Real incident and behaviour history.** Matrix already records concrete
   failure evidence in `docs/uncertain-effect-recovery.md` (F1–F7 transport and
   teardown cut-off incidents `sess-1795343291454` and `sess-1795399435399`),
   `docs/architecture/runtime-incident-ledger.md` (runtime incidents and cache
   disruptions), `docs/superagent-usage-patterns-2026-11.md` (12-session audit
   of premature stops, missing evidence and authorization boundaries, plus the
   2026-11-07 pilot showing why an always-on heavy coordinator LLM session was
   too expensive), `docs/sessions-delegate.md` (`EXECUTOR_CONTRACT_V4`,
   `owns` drift, reminder timers), `components/store/src/store/child_capacity.rs`
   (8 active / 32 total machine child caps) and
   `components/wire/src/machine_protocol/host_resources.rs` (disk watermark and
   cgroup `memory_headroom_bytes`).

### External prior art (primary sources)

- **Erlang/OTP Supervisor Behaviour**
  ([Design Principles](https://www.erlang.org/doc/system/sup_princ.html),
  [`supervisor` manual](https://www.erlang.org/doc/apps/stdlib/supervisor.html)):
  separates deterministic supervision policy from worker execution and bounds
  restarts with a sliding-window intensity cap (`intensity` in `period`
  seconds) that escalates rather than looping forever.
- **Circuit Breaker Pattern**
  ([Martin Fowler — CircuitBreaker](https://martinfowler.com/bliki/CircuitBreaker.html),
  [Resilience4j CircuitBreaker](https://resilience4j.readme.io/docs/circuitbreaker)):
  `Closed → Open → Half-Open` with sliding-window thresholds and bounded
  recovery probes; matches Matrix's existing `QuotaHolds` `probe_due`
  (`req-a8k4mg`) using real dispatches instead of synthetic polls.
- **LiteLLM Router**
  ([Routing](https://docs.litellm.ai/docs/routing),
  [Proxy Reliability](https://docs.litellm.ai/docs/proxy/reliability)),
  **OpenRouter**
  ([Model Fallbacks](https://openrouter.ai/docs/guides/routing/model-fallbacks)),
  **Portkey AI Gateway**
  ([Fallbacks](https://docs.portkey.ai/docs/product/ai-gateway/fallbacks)) and
  **Cloudflare AI Gateway**
  ([Fallbacks](https://developers.cloudflare.com/ai-gateway/configuration/fallbacks/)):
  separate per-deployment cooldowns (`Retry-After`, `allowed_fails`) from
  ordered opt-in fallback lists, sticky session affinity for prompt caches,
  step-audit metadata (`cf-aig-step`) and pre-stream vs mid-stream failover
  boundaries.
- **Vendor error contracts**
  ([Anthropic Errors](https://platform.claude.com/docs/en/api/errors),
  [Anthropic Rate Limits](https://platform.claude.com/docs/en/api/rate-limits),
  [OpenAI Error Codes](https://platform.openai.com/docs/guides/error-codes),
  [OpenAI Rate Limits](https://platform.openai.com/docs/guides/rate-limits),
  [Google Cloud API Errors](https://cloud.google.com/apis/design/errors),
  [Gemini API Troubleshooting](https://ai.google.dev/gemini-api/docs/troubleshooting)):
  distinguish account quota/rate limits (`429` / `RESOURCE_EXHAUSTED`), global
  overload (`529 overloaded_error` / `503 UNAVAILABLE`), spend/billing caps
  (`402` / `enforced_spend_limit_reached`), auth (`401`/`403`) and context
  length (`400` / `context_length_exceeded`).

Unlike stateless HTTP gateways, Matrix sessions hold **mutable git worktrees,
long prompt caches, durable background work and non-idempotent tool effects**.
Matrix therefore adapts OTP intensity bounds, circuit breakers and fallback
lists strictly to **structured lifecycle and dormant turn boundaries**, never
replaying an uncertain turn.

## Options & Trade-offs

### 1. Product naming (no clash with `src/supervisor.rs` or `superagent`)

| Option | Summary | Verdict |
| --- | --- | --- |
| A. Session Supervisor | Matches owner's casual phrase, collides directly with process Supervisor (`src/supervisor.rs`) and `docs/architecture/03-supervisor.md` | **Rejected.** Two unrelated "Supervisors" in code, logs and runbooks cause operational confusion. |
| B. Failover Profile | Clear for quota switching, too narrow once the mechanism also covers crash recovery, goal continuation and delegation checks | **Retained only for the failover sub-capability**, not the whole mechanism. |
| C. **Session Steward** (UI: **Steward**; config: **Steward Profile**; crate: `components/steward-rules`; actor: `steward:<session_id>`) | Single plain-English noun meaning "caretaker acting strictly inside owner-granted bounds"; no collision with Supervisor, Super-agent, Agent or Route | **Chosen.** |
| D. **Care Policy** / **Session Warden** | Plain alternatives if the owner prefers a policy-first or guard-first name | **Best alternative** (Owner Open Question P1). |

### 2. Core engine shape: deterministic policy vs model-backed agent vs hybrid

| Option | Summary | Verdict |
| --- | --- | --- |
| A. Always-on LLM supervisor session (Super-agent model) | Dedicated model session wakes on every event and decides what to do | **Rejected.** Fails when all models have 0 quota (infinite regress, violates Fixed Rule 4), burns ~222k input tokens per evaluation (`docs/superagent-usage-patterns-2026-11.md`), cannot enforce hard safety floors or at-most-once fences, and risks extra Anthropic traffic. |
| B. Purely deterministic rules only | Zero LLM involvement for any case | **Good for v1 (capacity, account, runtime, context, deterministic checks),** but cannot judge open-ended semantic behaviour (e.g. "stopped after one batch before finishing accepted scope" or "compaction forgot a constraint"). |
| C. **Deterministic core + optional, read-only, non-blocking Model Evaluator** | Pure Rust rules + ledger actor (`steward:<session_id>`) own 100% of safety, capacity/switching, account, runtime, context, budgets, authority and action execution at zero token cost; an optional bounded read-only model evaluator handles only opt-in semantic behaviour cases and degrades cleanly when out of quota | **Chosen.** Works identically when every model is out of quota, keeps all safety invariants in verifiable Rust, and cleanly subsumes `superagent` later. |

### 3. Delegation identity: (a) session with Steward vs (b) delegate to Steward vs (c) hybrid

Analyzed in full in **Delegation Model** below. **Chosen:** **(a) `session_id`
as the single stable identity** with an optional, authority-graded Steward,
plus explicit parent re-delegation for cross-Machine/fresh-worktree retries.

## Core Invariants (Fixed Rules)

1. **Claude account protection.** Official Claude (`claude-code`,
   `matrix-pi-anthropic`) runs only on OVH (`NoInet6Sockets`, `StaticIpv4`,
   `NativePassthrough`, `NativeOwned`, Guard A AND Guard B). Steward adds
   **zero** background polls, probes or keepalives to Anthropic, never raises
   per-account concurrency or emits prompt bursts, never auto-replays an
   uncertain Claude turn, holds Claude rate limits account-wide, and never
   picks Claude as an automatic target unless the owner explicitly lists that
   Claude Agent in the profile (and never uses Claude as the Model Evaluator).
2. **At-most-once delivery and dormancy.** Mutating actions (`SwitchAgent`,
   `CompactOrRollover`, `RestartWorker`) happen only when safe/dormant: never
   mid-turn while tool effects may still happen, never losing or duplicating a
   queued prompt or completion notice, and never bypassing `MayHaveSent` /
   `AbandonedUnknown` / `session_delivery_hold` / `uncertain_effect` fences.
3. **No loops, no flapping, full owner control.** Bounded intensity caps,
   circuit breakers, return hysteresis and monotonic budgets prevent loops.
   Every Steward action writes a clear transcript marker explaining what rule
   fired, which grant authorized it and why. The owner can turn Steward off
   globally, per folder or per session, pin a session and switch back anytime.
4. **Zero-quota resilience.** Every core rule, priority decision, switch,
   parking decision and reset-wake uses zero LLM tokens and zero Provider RPCs.
   When every model is out of quota, Steward still classifies, parks, surfaces
   reset times and wakes cleanly.
5. **No new legacy Hub state.** Pure rules live in an I/O-free Rust crate
   (`components/steward-rules`); durable per-session state lives in ledger
   actor `steward:<session_id>` in `home.sqlite3`. Zero new fields in
   `HubInner` and zero new legacy main-Store tables.
6. **Strict authority ceiling.** A Steward never holds more rights than its
   session's owner granted, and never approves permissions, spends unlisted
   money, logs in, publishes/pushes/deploys or widens access.

## 1. Case Catalogue

The table below covers every class of situation where a Matrix session needs
looking after, grounded in real codebase signals, specs, tests and incidents.

| Category & Case | Signal | Reliability | Action | Decider | Limit | Risk | Existing code |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Capacity: Quota used up** | Active `QuotaHolds` on `(account, group)`; cached `usedPercent >= 100`; Codex `ordinaryUsageAllowed == false` / `rateLimitReachedType != null` / `spendControlReached == true`; DeepSeek `isAvailable == false` | High (authoritative hold/collector) | `SwitchAgent` to next qualifying listed Agent, or `StopAndPark` (`ParkedAllExhausted`) + 1 durable `Wake` at `earliest_reset_at_ms` | Fixed rule | 3 switches/30m, 5/2h; zero synthetic probes | Unwanted quality drop or cache cold write (mitigated by `capability_floor`, manual return) | Partial: `QuotaHolds` (`account_controls/quota_hold.rs`), `sol_delegation/gate/quota.rs`; no auto-switch |
| **Capacity: Quota nearly used up** | Fresh cached usage ≥ 95% (`conserve_headroom` opt-in); stale/missing usage does not trigger | Medium (cache lag; never polls) | `SwitchAgent` at next dormant boundary before hitting mid-turn 429 | Fixed rule | Same switch cap; requires fresh cache (`req-v2a107`) | Premature switch on stale reading (mitigated by opt-in + freshness gate) | Partial: usage collectors + `usage/pools.rs`; no proactive switch |
| **Capacity: Rate limit (429)** | `antigravity_backend_refusal:rate_limited`, Claude `BackoffVerdict::Hopeless` (`429`) / ACP `-32003`, Matrix-Pi `_meta.quota.rate_limit` `last_429`, normalized Codex `429` | High (structured error/header) | Record `(account, group)` hold (account-wide for Claude). If proven `not_dispatched` (non-Claude): `SwitchAgent` then dispatch once. If post-`MayHaveSent`: park failed prompt as recovery draft, `SwitchAgent` while dormant for future turns | Fixed rule | Hold until `reset_ms` (fallback 1h); never replay uncertain prompt | Double side effects if replayed (blocked by `MayHaveSent` fence) | Partial: `controls/reconcile.rs` handles Antigravity only; `acp.rs` detects Claude `Hopeless` |
| **Capacity: Provider overload (529/503)** | Codex `provider-overloaded` (`serverOverloaded`), Anthropic `529 overloaded_error`, HTTP 500/502/503/504, `antigravity_step_failed` 5xx/network | Medium (often transient) | Keep worker alive; increment per-`(account, provider, group)` failure window; after 3 consecutive failures in 10m open circuit breaker (5m → 30m) and `SwitchAgent` when dormant | Fixed rule | 3 failures/10m before trip; backoff 5m → 30m; never replay mid-turn | Flapping on brief blips (mitigated by 3-fail window) | Partial: `provider-overloaded` keeps worker alive (`acp_session_conformance_tests.rs:1867`); no circuit breaker |
| **Capacity: Model retired** | `model_retired` (e.g. `gpt-6.2-*`), `MODEL_NOT_FOUND` non-recoverable step error | High | `SwitchAgent` to listed replacement in same capability band, else `StopAndPark` + `Escalate(Owner)` | Fixed rule | 1 switch per retirement; never pick unlisted model | Silent tier shift (mitigated by `capability_floor`) | Partial: Controller rejects `model_retired` for new work; existing sessions fail manually |
| **Capacity: No worker slot** | `capacity_waiters` lane full; `child_capacity.rs` (`MAX_ACTIVE=8`, `MAX_TOTAL=32`); browser `occupied_slots >= max_instances` | High | `Wait` in existing reservation lane / wake when slot frees; if deadline exceeded → `Escalate(Parent/Owner)` | Fixed rule | Bounded wait TTL; never bypass admission caps | Starvation / deadlocks if bypassing lock order | Yes: `capacity_waiters` (`store.rs`), `child_capacity.rs`; no Steward escalation on timeout |
| **Account: Login expired** | ACP `-32000` (`auth_required`), `isAuthStepFailure` (401/403), `token_expired`, `AuthenticationRequired`, `needs_reauth` | High | Mark Account `needs_reauth` (never auto-login); `SwitchAgent` to healthy candidate on a **different** Account, + `Escalate(Owner)` advisory | Fixed rule (Person re-auths) | 1 auth-mark per expiry; zero login loops | Credential lockout from retry loops (prevented by marking immediately) | Partial: error codes logged; no automatic cross-account switch |
| **Account: Held / unavailable** | `AccountState::{VerificationRequired, LocationUnsupported, Suspended}` in `account_controls` | High | Keep Account fenced/stopped; `SwitchAgent` to healthy candidate on a different Account, else `StopAndPark` + `Escalate(Owner)` | Fixed rule (Person recovers) | Same switch cap; never touch held Account | Violating vendor restriction (blocked by Account fence) | Yes for fencing (`account_controls.rs`); no automatic switch |
| **Account: Revoked / `Blocked` / `PolicyViolation`** | `AccountState::Blocked`, `AccountState::NeedsAttention` (`antigravity_policy_violation:*`), registry `revoking == true` or `enabled == false` | High (authoritative safety stop) | **Hard stop:** `StopAndPark { requires_human_ack: true }` + `Escalate(Owner)`. Never auto-switch around kill switch or tool-gate violation | Fixed rule → Person | Zero automatic retries or switches | Routing around an emergency kill switch or sandbox escape | Yes: `account_controls.rs` stops units; Steward preserves hard stop |
| **Runtime: Single worker crash** | `Status::Crashed` or `provider-empty-stream` / `provider-stream-interrupted` / `provider-incomplete-tool-call` with **no** `MayHaveSent` / uncertain effect | High | If `restart_on_clean_crash` granted and pre-effect/clean: wait for `crashed_drain` exit proof, then `RestartWorker(CleanRecycle)`. If mid-turn activity occurred: treat as uncertain outcome | Fixed rule | Max 2 clean restarts in 10m | Replaying partial tool effects (prevented by pre-effect gate) | Partial: `crashed_drain.rs`, `failure_hold` blocks auto-revive (`turn_lifecycle.rs`); no bounded clean restart |
| **Runtime: Worker crash loop** | ≥ 2 clean crashes in 10m on same Agent/Provider, or repeated worker startup failure (`startup_failure.rs`) | High | If crash is Provider-specific and fallback exists: `SwitchAgent` once; otherwise `StopAndPark` + `Escalate(Owner/Parent)` | Fixed rule → Person | Hard stop after 2 restarts + 1 switch | Infinite spawn thrash burning CPU/RAM | Partial: `startup_failure.rs` auto-trashes never-worked delegated children; `failure_hold` parks |
| **Runtime: Machine offline** | Runtime Machine or workspace Machine disconnected (`machine_control`); `egress_facts` expired (>90s) | High | Workspace Machine offline → `Wait` + `Escalate(Owner)` (after 15m / immediately on demand). Runtime Machine offline (Split) → skip candidates on that Machine; switch only to eligible online Machine (Slice 5) | Fixed rule → Person | Never relax OVH pin or `egress_facts` freshness | Moving Claude off OVH or stranding uncommitted workspace files | Partial: `peer_notices.rs` 15m offline alert; `machine_control` tracks presence |
| **Runtime: Transient disconnect** | Controller restart or Machine WS drop (e.g. 2026-11-23 37s outage in `docs/uncertain-effect-recovery.md`) | High | `DoNothing` / `Wait` while worker's `Invocation.operation_id` replay (≤180s) and L1/L1b recovery run | Fixed rule (Transport layer) | 180s worker bound; if exceeded → Uncertain Outcome | Premature switch causing duplicate effects | Yes: `worker_execution.rs` replay, keeper `ledger.rs`, L1/L1b (`docs/uncertain-effect-recovery.md`) |
| **Runtime: Disk or memory pressure** | `HostResources::below_disk_watermark()`, critical low `memory_headroom_bytes`, worker OOM kill (`MemoryMax`) | High | Pause new turns/switches on stressed Machine (`Wait`), `Escalate(Owner)` if sustained; host urgent retention runs separately | Fixed rule → Person | Never spawn extra workers on stressed host | Disk exhaustion corrupting SQLite/worktrees or OOM cascade | Partial: `host_resources.rs`, `background_jobs.rs` urgent retention; sessions unaware |
| **Runtime: Turn with uncertain outcome** | `MayHaveSent` without receipt, `AbandonedUnknown` (`req-ab5303`), `session_delivery_hold:*`, `cowboy.uncertain_effect` (F1–F7), crash/interrupt after tool call or output | High (trusted worker/K2 ledger) | **Hard stop:** `StopAndPark { requires_human_ack: true }` + `Escalate(Owner)`. Never auto-switch, never restart-and-replay | Fixed rule → Person | Zero auto-retries or switches until owner acks | Duplicate file edits, git commits or external side effects | Yes: `uncertain-effect-recovery.md`, `session_delivery_hold`, K2 `AbandonedUnknown` |
| **Context: Context too large / cold cache** | `error_rules` `provider-context-limit`; or idle cache age > `default_idle_minutes(provider)` with `context_used >= min_context_tokens` | High | If `rollover_on_context` granted and dormant: `CompactOrRollover(Rollover)` (fresh native context + ≤10 KiB Turn-0 digest). Else `Escalate(Owner)` suggesting `/compact` or rollover | Fixed rule | Max 1 rollover per 15m / per turn sequence | Losing subtle detail on rollover (bounded by digest + `sessions.search` pointers) | Yes: `context_rollover.rs`, `session_context_digest.rs` (manual/idle today) |
| **Context: Compaction failed** | In-provider `/compact` error, or second consecutive `provider-context-limit` immediately after compaction | High | If `rollover_on_context` granted: `CompactOrRollover(Rollover)` once; if still failing → `StopAndPark` + `Escalate(Owner)` | Fixed rule → Person | Max 1 fallback rollover after failed compact | Repeating broken compaction loops | Partial: `provider-context-limit` surfaces error only |
| **Context: Compaction lost the task** | Post-compaction/post-rollover reply diverges from opening objective or drops explicit requirements | Low–Medium (semantic) | Optional Tier 8 Model Evaluator checks opening goal + constraints vs post-compaction summary/reply; if drifted → `Continue` (re-injecting bounded goal anchor) or `Escalate` | Model (advisory) → Fixed rule executes | Max 1 anchor re-injection per compaction; skips if 0 quota | False-positive nudge interrupting valid pivot (mitigated by `observe` default + cap) | No (only `session_context_digest.rs` preserves opening goal on rollover) |
| **Behaviour: No progress / silent stall** | Session idle past threshold with active open goal/task, or Swarm member idle >180s (`req-e1000r`), or delegated child idle >30m (`peer_notices.rs`) | Medium (idle ≠ always stuck) | In goal/Swarm mode: 1 bounded `Continue` status check (if granted), else `Escalate(Parent/Owner)` | Fixed rule (optional Model check in Tier 8) | Max 1 stall nudge per idle gap; respect `MAX_REMINDERS=3` | Nagging a session legitimately waiting on external event | Partial: Swarm 180s Stall Watchdog; `peer_notices.rs` 30m idle reminder |
| **Behaviour: Repeating itself** | Deterministic loop detector: ≥3 identical tool-call/error fingerprints across consecutive turns, or identical failed command exit repeated without intervening edit | Medium–High (fingerprint) | First detection: `Continue` ("loop detected; change strategy or report `STATUS: blocked`") if granted; recurrence → `StopAndPark` + `Escalate(Parent/Owner)` | Fixed rule | 1 nudge, then hard park | Burning full token budget in a retry loop | Partial: `antigravity-acp` caps in-turn step auto-continues at 2; no cross-turn loop detector |
| **Behaviour: Asking when it should act** | Delegated executor ends with question to human instead of `STATUS: needs_context` (`EXECUTOR_CONTRACT_V4`), or asks to confirm already-authorized routine step (`docs/superagent-usage-patterns-2026-11.md` Finding 2) | Low–Medium (semantic; high risk of over-stepping) | In `observe`: `Escalate(Parent)`. In `coordinate` (delegated only, never bypassing real approvals): Model Evaluator verifies no approval/risk boundary is crossed → at most 1 `Continue` pointing to policy; **any** ambiguity → `Escalate(Owner/Parent)` | Model (advisory) + Fixed rule ceiling | Max 1 nudge/task; **never** auto-answers real approval/security/deploy questions | Violating owner approval boundary (Finding 5) — must fail closed to human | Partial: `superagent` pattern `delivery.follow-through` (never enabled in prod) |
| **Behaviour: Stopping before work is done** | Normal `EndTurn` reporting one batch finished while accepted scope or review findings remain (`docs/superagent-usage-patterns-2026-11.md` Finding 1) | Medium (semantic) | Optional Tier 8 Model Evaluator checks opening scope + last reply; `observe` → badge/escalate; `coordinate` → bounded `Continue` | Model (advisory) → Fixed rule executes | Max `max_continues` (default 3) per task; skips if 0 quota | Extra turns after owner wanted to stop (mitigated by opt-in + cap + 1-tap Pin/Off) | Partial: `superagent` `work.scope-continuation` & `review.follow-through` (unused in prod) |
| **Behaviour: Claiming completion without evidence** | Delegated `STATUS: done` with empty `EVIDENCE:` or dirty uncommitted worktree (`git status --porcelain` non-empty) or missing required commit hash; semantic evidence check (`Finding 3`) | High (structural) / Medium (semantic) | Deterministic Tier 7 check: if dirty tree or missing `EVIDENCE:` → 1 bounded `Continue` ("commit/attach command evidence") then `Escalate(Parent)`. Optional semantic check in Tier 8 | Fixed rule (structural); optional Model (semantic) | Max 1 structural nudge, then `Escalate(Parent)` | False reject on research-only tasks (rule checks task mode / `owns`) | Partial: workflow `Finish` enforces clean git (`req-e1000q`); ordinary delegations do not |
| **Behaviour: Leaving its assigned files** | `git diff --name-only <base>..HEAD` + dirty paths contain files outside delegation `owns` globs | High (deterministic git diff) | Tier 7 rule: 1 bounded `Continue` naming out-of-scope paths; if still outside `owns` → `StopAndPark` + `Escalate(Parent)` | Fixed rule | Max 1 corrective nudge, then hard park | Merging unrelated edits that break sibling parallel tasks | No: `owns` in `docs/sessions-delegate.md` is informational only today |
| **Behaviour: Model refusal / bad input** | `StopReason::Refusal`, `antigravity_prompt_rejected:image_answer`, non-recoverable `400 INVALID_ARGUMENT` | High | **Do not auto-switch** and never rewrite prompt to evade refusal; `DoNothing` (leave error visible) or `Escalate(Parent/Owner)` on delegated session | Fixed rule → Person | Zero auto-retries or switches | Prompt-manipulation / safety-policy evasion | Yes: surfaces turn error (`acp_prompt_finish.rs`) |
| **Waiting: Permission or question pending** | Native tool permission, elicitation, `docs.present` (`request_feedback: true`), `managed_call_approvals` | High | `Wait` + notify **Owner** directly (2m attention reminder, capped at 3). Never wake Parent, never auto-approve | Fixed rule → Person | Max 3 reminders; zero auto-approvals | Unauthorized tool/spend execution | Yes: `peer_notices.rs` 2m attention reminder, `managed_call_approvals` |
| **Waiting: Background job finished, nobody continuing** | S3 `peer_notices` / `approval_notices` / Matrix background command completed, session idle, notice queued or missed wake | High | Verify notice unclaimed & queue unpaused → dispatch notice once or `Continue` (if goal active & notice delivered without follow-up) | Fixed rule | At-most-once via K1/S3 notice ledger; respects `queue_paused` | Duplicate notice delivery (blocked by S3 notice ledger `dispatch_started_at_ms`) | Partial: S3 `peer_notices` (`chg-0hf36e`) designed, not shipped |
| **Waiting: Waiting for a child that is gone** | Active `peer_watches` / parent waiting on child session, subagent or workflow whose state became `trashed`, `deleted`, `failed` or startup-auto-trashed | High | Emit synthetic terminal notice `child_gone` to parent; `Escalate(Parent)` (or `Continue` parent with factual status) | Fixed rule | Once per missing child ID (idempotent) | Parent waiting indefinitely (24h watch TTL) for a dead child | Partial: `peer_watches` expire after 24h; `startup_failure.rs` auto-trashes children |
| **Delegation: Executor failed** | Startup failure (never ran a turn → auto-trash) vs runtime failure (`STATUS: blocked` / `needs_context` / crash loop / missing `STATUS`) | High | Missing `STATUS` footer only → 1 deterministic `Continue` asking for structured footer. `blocked` / `needs_context` / fatal failure → `StopAndPark` + `Escalate(Parent)` | Fixed rule → Parent | Max 1 format nudge; never guess answers to `QUESTION:` | Hiding real blocker or fabricating decisions | Partial: `startup_failure.rs`, `peer_notices.rs` |
| **Delegation: Wrong model for the task** | Session risk/task traits (`.matrix/risk.toml`) collide with `models/agents/*.json` `avoid` facts (e.g. `security_topic_interruptions`, `ui_design`), or repeated failures on Band 1–2 model | Medium–High (static traits) / Low (capability judgment) | On static trait collision with better listed Agent: `SwitchAgent` at dormant boundary (if `switch_agents` granted). On capability judgment: `Escalate(Parent)` recommending higher band — never silently upgrade into gated tiers (`Fable`, `Astra > high`) | Fixed rule (traits); Parent/Person (tier upgrade) | Never upgrade into gated/unlisted model | Cost/quota blowup or gated-model violation (`chg-tn61bc` Invariant 5) | Partial: `models/agents/*.json` `avoid` facts exist; not enforced mid-session |
| **Delegation: Budget or deadline exceeded** | `session_turn_budget:*`, `agent_turn_budget:*`, `GoalStatus::Limited` (`token_budget`), Steward `max_turns` / `max_auto_switches` / `max_continues` / `max_evals` / `deadline_at_ms` / `max_estimated_usd` | High (authoritative ledger counters) | `StopAndPark { reason: "budget_exceeded" }` + `Escalate(Parent/Owner)` | Fixed rule → Parent/Person | Hard ceiling; monotonic across switches/restarts | Runaway token spend or infinite loops | Partial: `effort_store.rs` per-turn tool budget, `delegation_goal.rs` token budget; no unified cross-switch budget |
| **Delegation: Result needs a check** | Child reached `STATUS: done` on a task whose delegation spec requires verification/review before integration | High | Deterministic checks run in child's Tier 7 (`owns`, clean commit, `EVIDENCE:` present). If an independent review call is required → `Escalate(Parent)` so Parent triggers `review.start` (Steward itself never starts reviews or delegates) | Fixed rule → Parent | Child Steward never calls `review.start` or spawns agents | Violating delegation boundary / uncontrolled review loops | Partial: `docs/sessions-delegate.md` planner checklist |
| **Goal: Long work over many turns** | Active `continue_goal` grant (`objective`, completion predicate / terminal `STATUS`), normal `EndTurn` without terminal `STATUS` | High (structured boundary) | Check Tiers 0–7 clear & budget remaining → `Continue` with bounded goal continuation prompt (or `StopAndPark` + `Escalate(Parent/Owner)` on terminal `STATUS` or budget limit) | Fixed rule (optional Model check for unstructured owner goals) | `max_turns`, `deadline_at_ms`, `token_budget`, `max_continues` | Runaway multi-turn loop if objective is ambiguous (mitigated by strict budget + 1-tap Stop/Pin) | Partial: Codex-only `delegation_goal.rs` (`_meta.cowboyGoal`); breaks on non-Codex or switch |

### Cases that do NOT belong in a Session Steward

A general mechanism stays reliable only if its boundaries are sharp. The
following concerns are explicitly **out of scope** for Session Steward:

1. **Host OS, NixOS, network, firewall or disk maintenance:** belongs to
   Columbus host tooling and Machine background maintenance (such as
   `background_jobs.rs` urgent Plugin generation retention). Steward only
   *observes* host resource pressure and parks/escalates.
2. **Authentication, OAuth logins, CAPTCHAs or credential refresh:** strictly
   human-owned security operations (`req-a8k4mc`). Steward marks `needs_reauth`
   and switches to another already-authenticated Account or notifies the owner.
3. **Approving permissions, spend, restricted models, pushes, merges, deploys
   or external PR actions:** human/parent governance. Steward surfaces pending
   approvals and enforces ceilings; it never clicks "Approve".
4. **Direct workspace mutations or Git conflict resolution:** Steward never
   edits files, runs arbitrary shell commands or resolves merge conflicts. It
   only inspects read-only metadata (`git status`/`diff` summary) and nudges
   the active Agent or escalates.
5. **Mutating host or Provider safety floors:** `PlacementFloor`, `SafetyFloor`,
   OVH Claude pins and `machine-floor.toml` are immutable inputs to Steward.
6. **Rewriting prompts to bypass model refusals:** `StopReason::Refusal` is
   never worked around automatically.
7. **Cross-owner actions or cross-Machine workspace migration:** Steward never
   touches another user's sessions or silently clones a worktree onto a
   different workspace Machine (re-delegation onto another Machine belongs to
   the Parent).
8. **Mid-stream token policing or low-level transport retries:** per-token
   inspection breaks prompt-cache stability and creates noise; RPC replay
   (`Invocation.operation_id`), L1/L1b forgotten-process recovery and
   `crashed_drain` exit proof belong in Worker/Machine/Runtime.

## 2. General Steward Architecture

### Core loop: Signals in → Decision → Closed Actions out

```mermaid
flowchart LR
    S["Typed Signals\n(Account, Usage, TurnEnd,\nWorker, Machine, WorkView,\nChild, Wake, Owner)"] --> SNAP["SessionSnapshot\n(read-only facts)"]
    SNAP --> ARB["Pure Rule Engine\n(components/steward-rules)\n9-Tier Precedence"]
    GR["StewardGrants ∩\nEffectivePolicy ∩\n¬NeverGrantableCeiling"] --> ARB
    BUD["Anti-Flap &\nMonotonic Budgets"] --> ARB
    ARB -. "Tier 8 opt-in only\n(read-only, skips at 0 quota)" .-> ME["Optional Model Evaluator\n(non-Claude analyst,\nstrict JSON verdict)"]
    ME -. "validated verdict" .-> ARB
    ARB --> ACT["Closed Action Set (8)\nDoNothing | Wait | Continue |\nSwitchAgent | CompactOrRollover |\nRestartWorker | Escalate | StopAndPark"]
    ACT --> K1["steward:<session_id> Actor\n(home.sqlite3 K1 commit + K2 effect\n+ Transcript Marker)"]
```

#### 1. Signals in (`StewardSignal`)

Steward wakes **only** on discrete, typed lifecycle events — never on timers
polling models and never on streaming text deltas:
- `AccountControlChanged { account_id, state, quota_holds }`
- `QuotaUsageObserved { account_id, provider, group, used_pct, resets_at_ms, fresh }`
- `TurnEnded { turn_seq, stop_reason, error_class, effect_certainty, has_status, dirty_paths }`
- `WorkerLifecycleChanged { status, failure_hold, crashed_clean, exit_proven }`
- `MachineHealthChanged { machine_id, connected, egress_fresh, below_disk, low_mem }`
- `QueueOrNoticePending { unclaimed_prompts, unclaimed_notices, queue_paused, editing }`
- `ContextHealthChanged { context_used, context_limit, cache_idle_ms, compact_failed }`
- `ChildStateChanged { child_id, state, terminal_status, reason }`
- `WakeFired { wake_id, reason }`
- `OwnerCommand { cmd: Pin | Unpin | Off | Reset | ManualSwitchBack | SetProfile }`

Each wake builds an immutable `SessionSnapshot` from authoritative stores/views
(identical whether backed by a Hub read adapter before Hub Sunset Stage 7 or
`session:<id>` actor after Stage 7).

#### 2. Closed Action Set (8 actions)

Every Steward decision resolves to **one** primary action from a small closed
enum (plus optional paired `Escalate` when stopping/parking):

| Action | Effect & execution boundary | Idempotency key |
| --- | --- | --- |
| `DoNothing` | Records no-op trace if notable; leaves session untouched | — |
| `Wait { reason, until_ms }` | Arms at most one durable ledger `Wake` (`req-ab5309`) or waits for next event; zero polls | `wake:<session>:<epoch>:<reason>` |
| `Continue { prompt, evidence_ref }` | Enqueues one bounded prompt into the session's durable queue when idle | `cont:<session>:<turn_seq>:<rule_id>` |
| `SwitchAgent { target_agent_id, reason_code }` | Runs S2/S1 `AdvanceSessionAgent` while dormant with Turn-0 / delta digest | `failover-<session>-<switch_seq>` |
| `CompactOrRollover { mode }` | Runs deterministic Context Rollover (`context_rollover.rs`) or in-provider `/compact` when dormant | `ctx:<session>:<turn_seq>:<mode>` |
| `RestartWorker { mode: CleanRecycle }` | Recycles a dead pre-effect worker after `crashed_drain` exit proof | `restart:<session>:<crash_seq>` |
| `Escalate { target: Owner \| Parent, reason_code, evidence }` | Sends one structured notice/banner/push to Owner or Parent without consuming session turns | `esc:<session>:<turn_seq>:<reason>` |
| `StopAndPark { mode: Parked \| PausedHumanRequired, reason_code }` | Freezes automatic Steward actions until recovery/wake or explicit Owner reset (paired with `Escalate`) | `park:<session>:<epoch>:<reason>` |

#### 3. Adding a new case without changing the core

Every case is a self-contained **Rule Module** implementing one pure trait in
`components/steward-rules`:

```rust
pub trait StewardRule: Send + Sync {
    fn id(&self) -> RuleId;
    fn priority_tier(&self) -> PriorityTier;
    fn required_grant(&self) -> GrantRequirement;
    fn evaluate(
        &self,
        snap: &SessionSnapshot,
        state: &RuleState,
        eval_result: Option<&ValidatedEval>,
    ) -> RuleOutcome;
}
```

`RuleOutcome` is strictly `NoMatch`, `Propose(StewardAction)`, or
`RequestModelEval(EvalSpec)` (allowed only for Tier 8 rules). To add a new
case:
1. Implement one pure `StewardRule` module and unit tests.
2. Add it to the static ordered `RULES` slice at its `PriorityTier`.
3. Reuse the existing 8 closed actions and existing `StewardGrants` (or map to
   an existing grant category).

The core engine — snapshot assembly, precedence arbitration, grant/ceiling
enforcement, anti-flap and budget counters, K1/K2 action execution, `Wake`
management and transcript markers — **does not change**.

#### 4. Priority ordering when several cases apply simultaneously

When multiple signals are present in one `SessionSnapshot` (for example:
quota exhausted **and** an uncertain tool effect **and** a pending goal
continuation), the engine evaluates `PriorityTier` strictly from **0 down to 8**
and stops at the first matching action:

| Tier | Domain | Typical outcome | Why this rank |
| --- | --- | --- | --- |
| **0** | Hard Safety & Uncertain-Effect Stops (`Blocked`, `PolicyViolation`, `MayHaveSent`/`AbandonedUnknown`/`uncertain_effect`, `revoking`, `Off`/`Pinned`) | `StopAndPark` + `Escalate(Owner)` (or `DoNothing` if `Off`/`Pinned`) | Safety and at-most-once fences preempt everything. |
| **1** | Host / Placement / Resource Floor (workspace Machine offline, `below_disk_watermark`, critical memory exhaustion, expired `egress_facts`) | `Wait` / `Escalate(Owner)` | Cannot run safely on an unhealthy or missing host. |
| **2** | Human-in-the-Loop Pending (tool permission, elicitation, `docs.present`, active composer `editing`, manual `queue_paused`) | `Wait` (+ bounded owner attention reminder) | Never race or talk over the human. |
| **3** | Active Native Work / Non-Dormant Guard (running turn, claimed notice dispatch, native background task, unknown worker pin) | `DoNothing` (defer mutating actions) | Never kill or swap a live worker. |
| **4** | Account & Capacity Health (quota hold/exhaustion, `needs_reauth`, account hold, circuit-broken overload, `model_retired`, `conserve_headroom`, worker slot wait) | `SwitchAgent` / `Wait` / `StopAndPark` | Restore a healthy runnable Agent before trying to continue work. |
| **5** | Runtime Recovery (clean pre-effect worker crash, crash-loop escalation, `Waiting::ChildGone`) | `RestartWorker` (capped) or `StopAndPark` + `Escalate` | Revive a clean worker before judging context or behaviour. |
| **6** | Context Health (`provider-context-limit`, failed compact, cold cache rollover) | `CompactOrRollover` or `Escalate(Owner)` | Ensure the next turn fits in context cleanly. |
| **7** | Budgets & Deterministic Verification (budget/deadline exceeded, missing `STATUS`, dirty tree/`EVIDENCE`, `owns` path drift, orphaned completed S3 job) | `StopAndPark` + `Escalate(Parent/Owner)` or bounded `Continue` | Enforce hard limits and objective checks before any model call. |
| **8** | Goal Continuation & Semantic Behaviour (multi-turn goal loop, premature stop, compaction lost task, semantic asking-when-authorized) | Bounded `Continue` / `Escalate` / `DoNothing` | Lowest priority; runs only when session is idle, healthy and within budget. |

Within one tier, rules run in static registration order and commit **at most
one** mutating action per `(session_id, turn_seq, signal_digest)`.

#### 5. Fixed rules vs optional Model Evaluator — and what a model may NEVER do

- **Fixed rules (100% of Tiers 0–7 + all enforcement):** zero tokens, zero RPCs,
  fully operational when every model has 0 quota.
- **Optional Model Evaluator (Tier 8 only):**
  - Invoked only when the owner enabled `model_review_behaviour` with an
    explicit non-Claude `analyst_agent_id`, Tiers 0–7 produced no action, the
    session is idle at normal `EndTurn`, and `evals_used < max_evals`.
  - Runs as a single bounded, read-only, tool-less structured JSON evaluation
    over a compact evidence packet (≤ 12 KiB: opening goal, acceptance
    criteria, last reply, compact diff/status summary). Never copies full
    transcripts and never uses Claude.
  - Returns `{verdict: "ok" | "continue" | "escalate", reason, cited_evidence,
    suggested_nudge}`. The deterministic core validates schema, checks
    `StewardGrants`, `NeverGrantableCeiling` and budgets, and translates it to
    `DoNothing`, `Escalate`, or (in `coordinate` mode only) a capped
    `Continue`.
  - **Zero-quota degradation:** if the evaluator Agent is out of quota, held,
    times out or returns invalid JSON, the core logs a warning and degrades to
    `DoNothing` (or `Escalate` if the rule asked for human attention). Tiers
    0–7 are never impacted.
- **Actions a model may NEVER take on its own (enforced in compiled Rust):**
  1. Approve tool permissions, elicitations, `docs.present` or restricted-model
     / paid-API gates.
  2. Spend unlisted money, switch to an unlisted Agent/Provider or pick Claude.
  3. Trigger OAuth logins, browser auth or credential refresh.
  4. Execute `git push`, `merge`, deploy, release, publish or external PR edits.
  5. Widen grants, tools, MCP bindings, sandbox mode, `owns` globs or floors.
  6. Override `Off`, `Pinned`, `Blocked`, `PolicyViolation` or `UncertainEffect`
     stops, or replay any uncertain prompt.
  7. Delete, kill or trash sessions, worktrees or other owners' resources.
  8. Raise or reset turn, switch, continue, eval, cost or wall-clock budgets,
     or schedule unbounded self-wakes.

## 3. Disposition of Existing Partial Supervisors & Multi-Vendor Swarm

Adding Steward must leave Matrix with **fewer** overlapping supervision
mechanisms, not one more.

| Existing mechanism | Current role (`main` `b6a9099b2`) | Disposition | Concrete target relationship |
| --- | --- | --- | --- |
| **Goal mode** (`components/wire/src/delegation_goal.rs`, `peer_notices/goal_creation.rs`) | Codex-only `_meta.cowboyGoal` loop continuing until terminal `STATUS` or `token_budget` | **Absorb** | Replace the Codex-adapter-only loop with Steward's Tier 7/8 `continue_goal` rule so multi-turn goals work identically across all Providers and survive provider switches and rollovers. Keep `_meta.cowboyGoal` read-compatible until retired. |
| **Super-agent** (`server/superagent/`, `hub_superagent.rs`, `docs/superagent-patterns.md`) | Dedicated heavy LLM coordinator session waking on `TurnEnd` with Markdown patterns and `superagent.follow_up` (never enabled in prod) | **Absorb & retire** | Migrate its proven ideas (scoped evidence packets, causal-chain idempotency, `observe` vs `coordinate`, follow-up caps) into Steward's optional Tier 8 Model Evaluator, retiring the separate coordinator session, wake loop and preference scope. |
| **Completion watches & reminders** (`peer_watches`, S3 `peer_notices`, `peer_notices.rs` 2m/15m/30m timers) | Durable completion notices (`single`/`wave`) + hardcoded 2m attention, 15m offline and 30m idle reminders | **Call primitives; absorb reminder policy** | Keep `peer_watches` and S3 `peer_notices` as the durable notice transport Steward **calls**. Absorb the 2m/15m/30m reminder timers into Steward's Tier 2/1/8 escalation rules so only one layer nudges. |
| **Executor contract** (`EXECUTOR_CONTRACT_V4`, `STATUS`/`QUESTION`/`EVIDENCE`, `owns`, `base`) | Prompt protocol and structured output footer (`docs/sessions-delegate.md`); `owns` is currently unenforced | **Leave alone as contract; enforce in Steward** | Keep the prompt contract lean and unchanged. Steward Tier 7 rules deterministically validate `STATUS`/`EVIDENCE` and check `git diff` against `owns`. |
| **Wakeups** (`hub_wakeup.rs` → Hub Sunset Stage 7 `Wake` `req-ab5309`) | Generation-scoped durable scheduled timers | **Call** | Steward schedules reset wakes (`ParkedAllExhausted`), return-dwell timers and deadlines through ledger `Wake` — zero new scheduler threads. |
| **Account holds** (`account_controls.rs`, `QuotaHolds`, `quota:<account>` actor) | Owner-wide account control states and per-group rate-limit holds (currently fed only by Antigravity) | **Call (and feed uniformly)** | Keep `account_controls` / `QuotaHolds` as the single source of truth; extend signal ingestion to all Providers so Steward reads and updates shared holds consistently. |
| **Crash recovery** (`crashed_drain.rs`, `startup_failure.rs`, `failure_hold`, L1/L1b/L2 uncertain-effect, split-keeper reconcile) | Low-level exit proof, drain fencing, transport replay and `failure_hold` | **Call low-level fences; absorb retry/escalation policy** | Keep exit proof, `MayHaveSent` ledgers and L1/L1b/L2 transport recovery strictly in Worker/Machine/Runtime. Steward reads their clean-crash vs uncertain signals to decide `RestartWorker` vs `StopAndPark`. |
| **Context rollover** (`context_rollover.rs`, `session_context_digest.rs`) | Idle cache-expiry hibernation + ≤10 KiB Turn-0 digest + `context_rolled_over` marker | **Call** | Steward calls `context_rollover` for Tier 6 context health and reuses `session_context_digest` for Tier 4 switch-over / switch-back digests. |
| **Automations** (`specs/domains/execution/automations.md`) | Scheduled/event triggers, browser step-up approved revision bindings (`req-rf4at2`), automation quota gate and latch | **Leave alone (optional composition)** | Trigger/schedule orchestration stays independent. An automation run may only use a Steward grant explicitly approved inside its signed revision binding. |
| **Workflows** (`docs/antigravity-stage4-run-workflow-design.md`, `cowboy-wf-*`) | Contained Python runner (`MemoryMax=20G`), deterministic RPC receipts, JSON-Schema `Finish` | **Leave alone (observe as S3 work)** | Workflow execution stays self-contained; Steward preserves running workflows across session switches and handles terminal workflow notices in the owning session. |
| **Swarm** (`docs/antigravity-stage3-swarm-design.md`, future multi-vendor `swarm:<id>` Pack actor) | Multi-agent shared board, tasks, read cursors, `child_capacity`, plus Antigravity-only 180s stall watchdog | **Leave topology alone; compose with Steward (absorb member watchdog/failover)** | See multi-vendor Swarm design below. |

**Net simplification:** Retires three separate partial supervision loops
(`superagent`, Codex-only `goal mode` and ad-hoc reminder/Swarm watchdogs)
into one optional `Steward` engine calling existing foundational primitives.

### How a future multi-vendor Swarm redesign uses Session Steward

When Swarm moves off Antigravity-only onto a multi-vendor `swarm:<id>` Pack
actor (`chg-n24pzc`):
1. **`swarm:<id>` owns only multi-agent coordination:** roster, shared board,
   channels, read cursors, task assignment, worktree sharding and unified
   `child_capacity` caps (`8 active / 32 total`). It stops duplicating
   per-member quota recovery, crash-retry logic or stall heuristics.
2. **Each Swarm member session carries an optional narrow Steward** derived
   from the Swarm's vendor allowlist and per-member budget slice (for example:
   `switch_agents` across Codex/Antigravity/DeepSeek + `restart_on_clean_crash`
   + `verify_deterministic` for its shard's `owns` paths).
   - If a member hits quota exhaustion, its Steward switches that member in
     place via S2 while preserving its `session_id`, worktree, board identity
     and read cursor.
   - Member task-level escalations (`Escalate(Parent)`) deliver to the **Swarm
     coordinator** on the board (via `NoticeKind::Swarm`), not directly to the
     human; owner-only faults (tool permission, auth expiry, uncertain effect)
     still go directly to the human.
3. **The Swarm coordinator session can itself carry a Steward**, so the
   coordinator also survives Provider quota exhaustion across vendors without
   orphaning its worker roster. Swarm's current 180s Stall Watchdog simplifies
   to emitting a `StallDetected` signal into the member's Steward / coordinator.

## 4. Delegation Model

### Comparing (a), (b) and (c)

| Model | Shape | Strengths | Weaknesses |
| --- | --- | --- | --- |
| **(a) Delegate to a session with an optional Steward** | Caller creates/delegates to `session_id`; an optional `steward:<session_id>` actor looks after that session in place and reports to parent | One stable identity (`session_id`) for transcript, worktree, S3 `session_work`, `peer_watches`, UI and audit; S2 swaps Agents cleanly inside it; zero new top-level entity during Hub sunset | Cannot by itself move a session's **workspace Machine** or spawn a fresh clean worktree if the host/worktree itself is wedged |
| **(b) Delegate a goal to a Steward that creates & replaces worker sessions** | Caller delegates to a standalone `steward_goal_id` object; Steward picks, spawns, kills and replaces child worker sessions | Can replace a worker across Machines or reset a wedged worktree | Creates a second top-level durable entity with duplicate UI, lifecycle, trash/delete semantics, split transcripts across replaced sessions and competing work ownership against S3 |
| **(c) Both under one stable identity** | One `session_id` backed by an optional Steward that handles in-session care via S2, while cross-Machine/fresh-worktree replacement stays an explicit parent re-delegation (or future parent-approved handoff) | Preserves (a)'s single identity and S3/Hub-sunset simplicity without pretending in-session care can solve host-level failure | Requires parent (planner, Swarm coordinator or human) to act on the rare `workspace_machine_offline` / `worktree_wedged` escalation |

### Assessment and challenge of the planner's view

The planner's current view — **(a) as the base (`session_id` is the stable
identity, the Agent behind it can change, Steward looks after it and reports to
the parent, and (b) is simply a Steward with more authority over the same kind
of session)** — is **fundamentally right for ~95% of delegated work** and far
better aligned with S1/S2/S3 and Hub sunset than introducing a separate
non-session supervisor entity.

**One concrete challenge to address explicitly:** pure (a) cannot hide two
structural boundaries:
1. **Workspace Machine failure or wedged worktree:** because a Matrix session
   owns one worktree on one workspace Machine (and until Slice 5, one runtime
   Machine), an in-session Steward cannot relocate the workspace to a healthy
   Machine or discard a conflicted branch on its own.
2. **Multi-worker fan-out:** a single session's Steward should never secretly
   spawn sibling sessions behind the caller's back (that blurs `child_capacity`,
   worktree ownership and cost visibility).

**Recommended design:** Adopt **(a) as the single base identity (`session_id`)**,
lift Turn 1's interactive-only limit so **delegated sessions may attach an
optional Steward** (while short single-shot managed calls `calls.start` /
`review.start` keep creation-time Routes `chg-tn61bc`), let a delegation
Steward hold bounded higher authority (`switch_agents` + `continue_goal` +
`restart_on_clean_crash` + `verify_deterministic`), and handle the rare
workspace-Machine/wedged-worktree wall by **escalating to the Parent** rather
than letting a child Steward spawn replacement sessions on its own.

### Report routing, nested supervisors and budgets

1. **Who receives reports (strict two-channel split, aligned with
   `docs/sessions-delegate.md`):**
   - **Direct to Owner (never wakes Parent or burns Parent tokens):** native
     tool permissions, elicitations, `docs.present` approvals, account
     `needs_reauth` / `Blocked` / `PolicyViolation`, host disk/memory/offline
     alerts, and `UncertainEffect` (`MayHaveSent` / `AbandonedUnknown`).
   - **To Parent (via S3 `peer_notices`; Owner for top-level sessions):**
     terminal delegation outcomes (`STATUS: done | done_with_concerns |
     needs_context | blocked`), exhausted failover or budget/deadline,
     unresolved `owns` drift, or fatal crash loop.
   - **Silent local audit (no parent wake):** routine successful switches,
     clean worker restarts, context rollovers and in-budget goal turns append
     structured markers to the child transcript and roll up into a compact
     summary field on the final completion notice.
2. **Nested supervisors & a child whose parent also has a Steward
   (Single-Owner Supervision Rule):**
   - A Steward supervises **only its own `session_id`**. A parent's Steward
     never reaches into a child session to switch its Agent, restart its worker
     or inject follow-up prompts — eliminating dueling supervisors by
     construction.
   - While child C is active (including across C's own Steward switches or goal
     turns), parent P's Steward observes C as `Working` and stays quiet.
   - When C's Steward parks or finishes (`Escalate(Parent)` / terminal
     `peer_notice`), or if C is trashed/deleted (`Waiting::ChildGone`), P
     receives a single typed `ChildStateChanged` signal. P's Steward (if
     enabled) then acts at P's level (e.g. waking P to process C's result, or
     escalating to P's parent/owner).
   - Because Stewards never spawn child sessions directly, supervisor nesting
     depth is bounded by existing `child_capacity` delegation depth.
3. **Budgets (monotonic sub-budget slicing):**
   - Every delegated session with a Steward carries a server-enforced
     `StewardBudget` that must be `<=` the parent's remaining allowance:
     `max_turns`, `max_auto_switches` (capped by anti-flap `3/30m, 5/2h`),
     `max_continues`, `max_model_evals` (default `0`), `deadline_at_ms` and
     optional `max_estimated_usd` / `max_tokens` (`req-v2a107`).
   - All counters live in `steward:<session_id>` in `home.sqlite3` and increase
     monotonically across Provider switches, worker restarts, context rollovers
     and Controller restarts — never reset except by explicit Owner action.
   - Hitting any limit transitions immediately to
     `StopAndPark { reason: "budget_exceeded" }` + `Escalate(Parent/Owner)`.

## 5. Authority and Owner Grants

### Subset invariant

Every Steward action must satisfy:

`effective_rights = owner_effective_policy ∩ profile_grants ∩ parent_sub_budget ∩ (¬NeverGrantableCeiling)`

No configuration, delegation brief, MCP call or model output can grant a
Steward rights the session's owner does not hold (`req-v2c002`, `req-v2a101`).

### Owner-grantable capabilities (`StewardGrants`)

Steward Profiles (`sp-<6-char>` via `model::short_id`) are **person-only** to
create, edit or delete (`owner_only_preference`, `req-a8k4mc` and `chg-dn35k8`
Decision 33, enforced on both HTTP and MCP). A profile grants a closed set of
up to 6 capabilities — all **Off** unless explicitly granted:

| Grant | Schema | Default | What it authorizes |
| --- | --- | --- | --- |
| `switch_agents` | `Option<FailoverConfig>` (`candidates: agent_id[1..=8]`, `capability_floor`, `trigger`, `return_policy`) | `None` | Dormant S2 switch strictly among owner-listed Agents; Claude and `billing == "api"` entries require explicit inclusion + UI warning chip. |
| `restart_on_clean_crash` | `Option<RestartGrant>` (`max_restarts_per_10m`, default 2) | `None` | Clean worker recycle strictly when pre-effect (no `MayHaveSent`, no `UncertainEffect`, exit proven). |
| `rollover_on_context` | `bool` | `false` | Deterministic Context Rollover on `provider-context-limit` or cold-cache threshold. |
| `verify_deterministic` | `Option<VerifyGrant>` (`check_owns`, `check_status_evidence`, `max_nudges`, default 1) | `None` | Deterministic git-diff / `STATUS` / `EVIDENCE` checks with capped `Continue` or `Escalate(Parent)`. |
| `continue_goal` | `Option<GoalGrant>` (`max_turns`, `deadline_ms`, `token_budget`) | `None` | Multi-turn continuation until terminal `STATUS` / completion predicate or budget cap. |
| `model_review_behaviour` | `Option<ModelEvalGrant>` (`analyst_agent_id`, `mode: observe \| coordinate`, `max_evals`, `max_continues`, `pattern_ids[]`) | `None` | Optional Tier 8 read-only semantic check using an explicit non-Claude Agent; `observe` only logs/escalates, `coordinate` may emit capped `Continue`. |

Plus an explicit boolean `allow_for_delegated_children` (default `false` for
profiles containing Claude or paid APIs, `true` opt-in for non-Claude
subscription profiles) controlling whether a parent agent may attach this
owner-defined profile when delegating a child session.

### Unbreakable ceiling (`NeverGrantableCeiling`)

Compiled directly into `components/steward-rules` — impossible to enable via
any profile, flag, MCP call or prompt:
- Never approve tool permissions, elicitations, `docs.present` or gated-model /
  paid-API prompts.
- Never spend unlisted money or switch to an unlisted Agent, unlisted Claude
  account or gated tier (`claude-fable-*`, `gpt-6.3-astra` above `high`).
- Never start OAuth logins, browser auth or credential refresh.
- Never run `git push`, `merge`, deploy, release, publish or external PR edits.
- Never widen tools, MCP bindings, sandbox mode, `owns` paths or
  `PlacementFloor`/`SafetyFloor`.
- Never replay an uncertain turn (`MayHaveSent`, `AbandonedUnknown`,
  `UncertainEffect`) or override `Blocked`, `PolicyViolation`, `Off` or
  `Pinned`.
- Never delete/trash sessions, worktrees or other owners' resources.

### What AI agents may do via Matrix MCP

- Read their own session's Steward state, active grants, remaining budgets and
  list of owner-defined Steward Profile summaries.
- **Narrow** their own session (`pinned: true`, `steward: off`, or tighten a
  remaining budget).
- When delegating a child session, select an existing owner-defined profile
  whose `allow_for_delegated_children == true` and pass a sub-budget `<=` their
  own remaining budget. Agents can **never** create, edit or widen profiles.

### How grants and activity are shown

- **Settings → Steward Profiles:** Plain-English toggle list for the 6 grants,
  ordered candidate list with amber warning chips on Claude, paid-API or
  `coordinate` model-nudge entries, plus owner default selector.
- **Folder Settings & Session Settings:** Sparse inheritance (`inherit` | `off`
  | `sp-…`) via additive `DefaultKey::StewardProfileId` in
  `components/store/src/session_folders/defaults.rs`, plus one-tap **Pin
  current agent** toggle.
- **Session Header (Desktop) / Pill + Bottom Sheet (Phone):** Active Steward
  chip showing profile name + grant badges (e.g. `Steward: Coding · Switch`)
  and remaining budgets (`Switches 1/3`, `Goal 4/20`), plus **[Switch back]**,
  **[Pin here]** and **[Turn off]**.
- **Delegation Card:** Shows the child's Steward Profile, sliced sub-budget and
  `owns` scope.
- **Transcript Markers:** Every Steward action appends a compact, expandable
  marker citing `ruleId`, `grantUsed`, `reasonCode` and `budgetAfter`.

## 6. First Case in Full Detail: Automatic Provider Switching

Automatic Provider switching is **Steward Case 1** — a Steward Profile with
only `switch_agents` enabled (`FailoverConfig`).

### Real shape of quota and error signals per Provider (`b6a9099b2`)

| Provider | Turn-level quota / failure signals in code & tests | Proactive usage observations | Placement & split limits |
| --- | --- | --- | --- |
| `antigravity` | `antigravity-acp/evidence.mjs` + `proxy.mjs`: `antigravity_backend_refusal:{rate_limited, verification_required, location_unsupported, suspended, unknown_refusal}`, `antigravity_policy_violation:<tool>`, `antigravity_prompt_rejected:image_answer` (`not_dispatched`), `antigravity_step_failed:<code>` (up to 2 in-turn auto-continues; `401/403` and `MODEL_NOT_FOUND` non-recoverable). Feeds per-group `QuotaHolds` (`gemini` vs `claude_gpt`, account-wide for `argon`/`orchestrator`/unknown). | `agy-proxy --cowboy-usage` (`usage.mjs`): `rateLimitsByLimitId` (`Gemini Models`, `Claude and GPT models`), `usedPercent`, `resetsAt` (5h & weekly). | Split (`jsonrpc_v1`) and colocated direct-native (`antigravity-runtime`). |
| `codex` | `plugins/codex/provider.json` `error_rules`: `serverOverloaded` → `provider-overloaded` (`keep_worker_alive: true`, never replayed; `acp_session_conformance_tests.rs:1867`). Quota exhaustion (`429`/usage limit) currently unclassified text (normalized in Slice 1); auth via ACP `-32000` / `token_expired` / `401`. | `plugins/codex/collector/index.js` (`account/rateLimits/read`): `windowDurationMins` (300, 10080), `usedPercent`, `resetsAt`, `ordinaryUsageAllowed`, `rateLimitReachedType`, `spendControlReached` (`sol_delegation/gate/quota.rs:60-115`), reset credits. | Split (`jsonrpc_v1`) and colocated on Hawk/Falcon/OVH. |
| `claude-code` | `src/acp.rs:1023,3698-3785`: SDK `system/api_error` `429` + `retryInMs` → `BackoffVerdict::Hopeless` when `> WATCHDOG_IDLE` (`acp_session_conformance_tests.rs:1117`); ACP `-32003` (`quotaExceeded`); `/_meta/_claude~1rateLimit` (`plugins/claude-code/host.json:63`). `error_rules`: `provider-context-limit`, `provider-empty-stream`, `provider-stream-interrupted`, `provider-incomplete-tool-call`. | `plugins/claude-code/collector/usage.js`: `five_hour`, `seven_day`, `seven_day_opus`, `seven_day_sonnet`, `weekly_scoped`, `extra_usage`. **Zero added polls/requests.** Account-wide rate-limit holds (`chg-n24pzc`). | **OVH only** (`egress-ovh`, `ipv4-static`, `NoInet6Sockets`, `NativePassthrough`, `NativeOwned`). Split (`jsonrpc_v1`) to Hawk/Falcon workspaces. |
| `matrix-pi-{openai,anthropic,gemini,deepseek}` | Passive `_meta.quota.rate_limit` (`req-p8v4km`, `matrix-pi-extension.mjs:20-34`, `request_observation/tests.rs:638`) carries `{provider, status, observed_at, headers}` (`anthropic-ratelimit-*`, `x-ratelimit-*`, `retry-after`) on completion and `429`/`5xx`; retains `last_429`. `error_rules`: `provider-context-limit`. | Passive token/cost estimates (`req-d4t7wk`) and last headers (`req-z9n3ka`); DeepSeek variant also reads balance collector. | All Split (`jsonrpc_v1`). `matrix-pi-anthropic` OVH-only API key (`execution_required: true`). `matrix-pi-gemini` `Floor::Ultra`. Paid APIs require explicit opt-in. |
| `claude-deepseek`, `codex-deepseek`, `deepseek-harness` | `error_rules`: `provider-context-limit` (plus `provider-empty-stream`, `provider-incomplete-tool-call` on `claude-deepseek`). Balance exhaustion via API error / collector. | `plugins/claude-deepseek/collector/index.js`: `status: "available" \| "exhausted"`, `isAvailable`, `balanceInfos`. | `deepseek-harness` Split (`jsonrpc_v1`); `claude-deepseek`/`codex-deepseek` colocated only (`execution: null`). `claude-deepseek` requires attested Anthropic egress denial (`req-v2a102`). |
| `grok` | No `error_rules` yet (normalized in Slice 1); auth via ACP `-32000` / `AuthenticationRequired`. | `plugins/grok/collector/index.js`: `creditUsagePercent`, `_x.ai/billing` reset credits. | Colocated only (`execution: null`). |

### Failover configuration & precedence

`FailoverConfig` inside a Steward Profile has 4 fields:
- `candidates`: ordered `agent_id[]` (1–8 owner-owned `chg-dn35k8` Agents;
  unlisted Agents are never chosen; Claude & paid APIs require explicit listing)
- `capability_floor`: `"same_tier"` (default) | `"allow_one_step_down"` | `"any_listed"`
- `trigger`: `"on_exhaustion"` (default) | `"conserve_headroom"` (cache-only
  95% used / 5% remaining; never polls)
- `return_policy`: `"manual"` (default) | `"auto_when_recovered"`

**Precedence:** live Service kill switch `sessions.steward_enabled` (default
`false` during rollout, then `true`; `src/config.rs`) → Owner default
(`default_steward_profile_id`, default `null` = **Off**) → sparse Folder
default (`DefaultKey::StewardProfileId`) → per-session (`inherit` | `off` |
`sp-…`) + `pinned: bool`. If the session's starting Agent is not in
`candidates`, it acts as implicit rank 0 primary and `candidates` are ordered
fallbacks. Sessions with Steward **Off** preserve `chg-dn35k8` Decision 19
verbatim.

### Capability-similar model selection (`select_fallback`)

Because `models/catalog.json` benchmark tiers are often provisional or empty
(`models/report.md`), similarity uses a versioned integer **Capability Band
(1–4)** — never hardcoded in Rust:
1. `models/catalog.json` tier when decided (`flagship=4`, `strong=3`,
   `workhorse=2`, `value=1`);
2. Otherwise an audited curated `capability_bands` table in
   `models/routing.json` (checked by `score.ts --audit` against
   `models/models.json`; unmapped presets resolve to `unknown` and fail closed
   under `same_tier`).

Illustrative bands on `b6a9099b2`:
- **Band 4 (`flagship`)**: `gpt-6.3-astra:high/xhigh/max`,
  `claude-opus-5-6:high/max`, `claude-fable-5-2:high/max`, `gemini-4-neon:xhigh`
- **Band 3 (`strong`)**: `gpt-6.3-astra:medium`, `claude-opus-5-6:default`,
  `gemini-4-neon:high`, `gpt-6.2-sol:high/max`, `grok-4.7:xhigh`
- **Band 2 (`workhorse`)**: `claude-sonnet-5-6:medium/xhigh`,
  `gemini-helium:high/xhigh`, `deepseek-v4.1-flash:max`, `gpt-6.3-astra:low`
- **Band 1 (`value`)**: `claude-haiku-5-5:low`, `gemini-4-hydrogen:high`,
  `gpt-6-luna:max`

**Ordered filter pipeline (`select_fallback`):**
1. **Authority & floors:** owner matches; Agent not archived; passes
   `PlacementFloor` (Guard A AND Guard B) and `SafetyFloor` (`req-v2a102`);
   Claude/paid-API explicitly listed and within spend caps (`req-v2a107`);
   never auto-upgrades from an ungated session into a gated tier
   (`claude-fable-*`, `gpt-6.3-astra` above `high`; `chg-tn61bc` Invariant 5).
2. **Placement & execution:** runtime Machine online with fresh `egress_facts`
   (≤90s where required) and equal to `session.machine_id` (until Slice 5 adds
   cross-runtime-Machine same-workspace handoff). Split sessions check
   `retain_split_binding` (`jsonrpc_v1` + keeper `executor_digest`, excluding
   `claude-deepseek`, `codex-deepseek`, `grok`). First colocated Antigravity
   move checks worktree attestation (`req-sg1a08`).
3. **Health, holds & circuit breaker:** `AccountState == Ok`, or `RateLimited`
   only on a different Antigravity quota group (`req-a8k4mg`); no active
   `QuotaHolds` on `(account, group)`; circuit breaker not `Open`; cached usage
   not exhausted (`< 100%`, or `< 95%` on fresh cache under
   `conserve_headroom`; `on_exhaustion` never polls an `Ok` candidate).
4. **Traits & capability band:** exclude candidates violating
   `models/agents/*.json` `avoid` facts for the session's `.matrix/risk.toml`
   traits. Apply `capability_floor` vs current band `B_cur`: `same_tier`
   (`B_cand == B_cur != unknown`), `allow_one_step_down` (`B_cur`, then
   `B_cur - 1`, ties keep owner order), or `any_listed` (owner order, still
   refusing unapproved gated tiers).
5. **No qualifying candidate:** never choose an unlisted Agent or relax a
   floor. Park in `ParkedAllExhausted` with per-candidate skip reasons,
   `earliest_reset_at_ms` and at most **one** durable `Wake` (if ≤ 8 days and
   unpaused), surfacing healthy lower-tier listed Agents as one-click manual
   options in UI.

**OVH Split note for Claude:** S1/S2 `AdvanceSessionAgent` runs on one runtime
Machine (`meta.machine_id`). In Slice 3, a Hawk-workspace session running
`claude-code` Split on `ovh` can immediately fail over to another `jsonrpc_v1`
Agent already admitted to run Split on `ovh` (reusing the exact Hawk keeper via
`retain_split_binding`). Switching directly from `ovh` Split to `hawk`
Colocated requires the cross-runtime-Machine handoff in Slice 5.

### Carryover of session state and first-turn token cost

| Artifact | Carryover behavior across switch |
| --- | --- |
| **Conversation & transcript** | Same `session_id`, worktree, branch, files and full history (`req-sg1a09`), separated by an `agent_switched` boundary marker. |
| **Fresh target (`resumesNative: false`)** | Fresh native conversation. First prompt attaches a deterministic, XML-escaped **Turn-0 Handoff Digest** (`src/session_context_digest.rs`, global cap **≤ 10 KiB UTF-8**, ~2.5–3k tokens): switch reason (`from` → `to`, `before` seq), opening goal (≤ 1.2 KiB), last 3 user requests (≤ 2.4 KiB), previous agent's last reply (≤ 4 KiB), touched paths (≤ 1 KiB), compact active-work summary (≤ 1 KiB) and on-demand `matrix_read` pointers (`sessions.search`, `sessions.history`). |
| **Resumed switch-back (`resumesNative: true`)** | Reuses retired `session_agents.agent_session_id` (`req-sg1a03`) **only** while prompt cache is within `default_idle_minutes(provider)` (or `context_used < min_context_tokens`), attaching an intervening-segment delta digest covering `[prev_switch_seq .. current_switch_seq)`. If cold and large, automatically rolls over (`resumesNative: false`) with Turn-0 digest instead of paying a cold cache write. |
| **Session-owned work (S3)** | Managed calls, peer watches, Matrix background commands, durable subagents, swarms, workflows and scheduled wakeups belong to `session_id` (`chg-0hf36e`) and continue undisturbed. |
| **Provider-bound native work** | Native background tasks (`background_tasks > 0`), pinned workers (`worker_pins != Some(0)`), native subagents and `native_fork_staging` block switching until finished. |
| **Durable notices (S3)** | Unclaimed notices (`dispatch_started_at_ms IS NULL`) remain queued and deliver once to the new Agent. Claimed/in-flight notice attempts block switching until settled or fenced. |
| **Approvals** | Durable `managed_call_approvals` (`req-s3wk03`) survive on `parent_session_id`. Native tool permissions and elicitations block switching until answered. Restricted-model / paid-API approvals never transfer to a different target. |
| **Queue & drafts** | Unclaimed queued prompts stay in FIFO order (`req-hd4k8w`), carrying over without loss or duplication. Manual `queue_paused` is preserved. `session_delivery_hold` and unresolved recovery drafts block switching. User/scheduled drafts survive unchanged; active composer `editing` lock defers switching. |

**First-turn token cost:** Fresh cross-Provider switch pays 1 cold write of the
target Provider's system prompt + MCP manifest (~10–25k tokens) + Turn-0 Digest
(≤ 10 KiB ≈ 2.5–3k tokens) + user prompt = **~15–30k uncached tokens** (vs
150k–400k if full history were replayed); Turn 2+ hits prompt cache normally.
Warm switch-back reads cache (~0.1× cost) + ~1–3k delta digest; cold
switch-back rolls over cleanly, avoiding the 80k–333k+ cold-write spikes
recorded on Hawk (`components/store/src/context_rollover.rs:10-16`).

### State machine, crash points, at-most-once rules, anti-flapping and markers

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> WaitingDormancy: SwitchAgent / Rollover / Restart proposed
    Idle --> ParkedAllExhausted: all candidates ineligible/held
    Idle --> PausedHumanRequired: Tier 0 stop / flap cap / budget exhausted

    WaitingDormancy --> Executing: dormant + reservation held (op_id committed in K1)
    WaitingDormancy --> Idle: timeout or user pinned/cancelled

    Executing --> ActiveFallback: SwitchAgent committed
    Executing --> Idle: Continue / Rollover / Restart committed or pre-effect abort
    Executing --> PausedHumanRequired: unrecoverable execution error

    ActiveFallback --> WaitingDormancy: fallback exhausted or auto_when_recovered eligible
    ActiveFallback --> ParkedAllExhausted: fallback exhausted and none left
    ActiveFallback --> Idle: manual Switch Back or Steward off
    ActiveFallback --> PausedHumanRequired: Tier 0 stop / flap cap / budget exhausted

    ParkedAllExhausted --> Idle: durable Wake or quota/usage change or owner action
    PausedHumanRequired --> Idle: explicit owner Resume / Reset / Manual Switch
```

#### Crash points and at-most-once guarantees

Every mutating action commits a deterministic K1 `op_id` (`req-ab5302`) before
any K2 effect executes:

| Crash point | Durable state on reopen | Recovery action |
| --- | --- | --- |
| 1. Before K1 commit of action | Triggering prompt/notice remains in durable queue (`req-hd4k8w`) | Next signal scan re-evaluates cleanly; zero sends occurred. |
| 2. After K1 `Executing(op_id)`, before S1 `plan_agent_advance` | Actor in `Executing(op_id)`; no S1 row | Actor re-issues `SwitchSessionAgent(op_id)` idempotently; queue stays fenced. |
| 3. During S1 `planned` / `stop_requested` / `machine_advanced` | S1 `session_agent_advances` row + `restore_agent_advance_reservations` (`req-sg1a07`) | `AgentAdvanceDriver::drive(session, op_id, Resume)` finishes forward to `committed` or aborts only on Machine abort tombstone. |
| 4. After S1 `committed`, before actor settles `ActiveFallback` | S1 row is `committed`; `agent_switched` marker written once | `drive(..., Resume)` returns `Committed` idempotently; actor releases reservation; queue dispatches prompt **once** with `Carrier` CAS digest (`session_context::claim_carrier`). |
| 5. After prompt handoff (`MayHaveSent`) on new Agent | Prompt in `in_flight` / K2 `MayHaveSent` (`req-ab5303`) | Owned strictly by turn-recovery / `AbandonedUnknown`; Steward never replays or switches. |
| 6. While `ParkedAllExhausted` with armed `Wake` | Ledger `Wake` `matrix.wake.<epoch>.<entry>` (`req-ab5309`) | Fires once into `steward:<session_id>`, re-evaluates holds with zero synthetic probes, resumes via normal gates. |

#### Anti-flapping limits, additive marker and switch-back

- **Switch intensity cap (OTP `MaxR`/`MaxT`):** max **3 automatic switches in
  30 min** and **5 in 2 hours** per session. Breaching enters
  `PausedHumanRequired { reason: "switch_limit_reached" }`. Manual owner
  switches reset the counter.
- **Per-candidate holds & circuit breaker:** quota holds bench
  `(account, group)` until `reset_ms` (fallback 1h, `req-a8k4mg`). Transient
  overload/5xx trips `Open` after **3 consecutive failures in 10 min**
  (cooldown 5m → 30m, cleared on first normal turn completion).
- **Return hysteresis (`auto_when_recovered` only):** returning to primary A
  requires: (a) A's hold/circuit cleared AND fresh remaining headroom ≥ 15% (10
  points above 5% `conserve_headroom`) or hold expired ≥ 5m, (b) dwell on B ≥ 1
  completed turn AND ≥ 5 min (unless B exhausted), and (c) dormant session
  within intensity cap.
- **Additive `agent_switched` marker (`req-sg1a09`):** preserves all S1 fields
  (`sessionUpdate`, `at`, `before`, `fromAgent`, `toAgent`, `provider`,
  `providerAccountId`, `resumesNative`) and appends optional fields only:
  `initiator` (`"owner"` | `"steward_failover"` | `"steward_return"`),
  `ruleId`, `grantUsed`, `reasonCode`, `fromAgentId`, `toAgentId`, `fromLabel`,
  `toLabel`, `stewardOpId`, `digestBytes`, `budgetAfter`. Rollback-safe for S1
  readers.
- **Manual switch-back & Pin:** one click at any time (even when pinned or
  `sessions.steward_enabled` is off), invoking S2 `SwitchSessionAgent` against
  the retired `session_agents` row (`req-sg1a03`).

### UI experience (Desktop and Phone — description only)

- **Healthy on primary:** subtle badge on the active Agent chip showing the
  Steward Profile name (and lock icon when pinned); zero banners.
- **Switched to fallback (Desktop):** slim bar under session header:
  `Steward switched to Antigravity · Gemini 4 Neon (from Codex · Astra — quota exhausted until 15:00)`
  with **[Switch back]**, **[Pin here]** and **[Steward settings]**.
- **Switched to fallback (Phone):** single-line pill above composer
  (`Fallback: Gemini Neon · Codex resets 15:00`); tap opens a bottom sheet with
  active grants, remaining budget counters, candidate status, **[Switch back]**,
  **[Pin here]** and **[Turn off Steward]**.
- **Parked — all candidates unavailable:** amber banner showing earliest reset
  time, expandable per-candidate skip reasons, **[Wait for reset]** and
  **[Switch manually…]** (listing healthy lower-tier candidates when
  `same_tier` held them back).
- **Human action required:** warning banner for uncertain outcome, `Blocked`,
  `PolicyViolation`, budget exceeded or switch-limit reached, with
  **[Inspect & continue]** or **[Reset Steward]**.
- **Transcript divider:** extends S1's `agent_switched` line with plain reason,
  grant badge and digest size (`Steward · Quota exhausted: Codex (Astra Medium)
  → Antigravity (Gemini 4 Neon) · Digest 2.1 KB`) plus an expandable audit
  drawer. Push notifications fire only on `ParkedAllExhausted` or
  `PausedHumanRequired`, never on routine successful switches.

## 7. Small First Version, Implementation Order & Extensibility Proof

### Prerequisites from S3, S2 and Hub Sunset (plain statement)

- **Slice 1 needs NONE of S3, S2 or Hub Sunset** and ships immediately on
  `main` (`b6a9099b2`).
- **S3 (`chg-0hf36e`) is required before Slice 2** so durable `peer_notices`,
  `approval_notices`, `managed_call_approvals`, admission locks and
  `session_work` preserve background work across automatic switches.
- **S2 (in-place switch from `chg-y04py9`) is required before Slice 2** to
  supply production `SwitchSessionAgent`, idle hibernation, agent-scoped cache
  reset, Turn-0 digest wiring and relaxing S1's `queue.is_empty()` check to
  retain unclaimed queued rows under the advance reservation.
- **Hub Sunset Stage 1 (`chg-n24pzc` Rust actor slots in `home.sqlite3`) is
  required before Slice 2** so `steward:<session_id>` persists solely on the
  ledger with zero `HubInner` state. Before Stage 7, the actor reads session
  state via a thin read trait; after Stage 7, it talks to `session:<id>` with
  zero edits to `components/steward-rules`.
- **Hub Sunset Stage 4 (`matrix/claude-safety`) and P2/P3 (`chg-qrmhf1`) are
  required before Slice 3** (Claude participation).

### Ship-alone implementation slices

| Slice | Ships alone & value delivered | Depends on | Files owned |
| --- | --- | --- | --- |
| **Slice 1 — Tiny general core, normalized signals, capability bands, Steward Profiles & advisory mode** | **Useful alone on `main`:** builds the pure `components/steward-rules` core (trait, 9-tier arbitrator, `StewardGrants`, `NeverGrantableCeiling`, budgets, Case 1 failover rule); normalizes Provider error/quota signals (zero new Anthropic traffic); adds audited `capability_bands` in `models/routing.json`; adds person-only Steward Profiles + sparse folder default + session pin; shows one-click **"Recommended switch"** banner and shadow logs when sessions park today. | None (`b6a9099b2`; parallel with S3, S2, Hub Sunset 1–6) | `components/steward-rules/**`, `models/routing.json`, `models/scripts/score.ts`, `components/store/src/session_folders/defaults.rs`, `components/store/src/store/preferences/**`, `components/server-accounts/src/server/provider_accounts/controls/**`, `components/server-runtime/src/server/steward/**`, `web/src/steward/**` |
| **Slice 2 — `steward:<session_id>` actor + automatic non-Claude switching (interactive & delegated)** | Ships full automatic pre-dispatch & dormant switching on same runtime Machine (`codex`, `antigravity`, `deepseek-harness`, `matrix-pi-{openai,gemini,deepseek}`), durable `steward:<session_id>` actor in `home.sqlite3`, additive `agent_switched` fields, Turn-0 active-work summary, `ParkedAllExhausted` wake, anti-flapping caps, delegation sub-budgets, manual Switch Back/Pin UI and `sessions.steward_enabled` kill switch. | Slice 1 + **S3** + **S2** + **Hub Sunset Stage 1** | `components/server-runtime/src/actor_runtime/steward/**`, `components/server-runtime/src/server/steward/**`, `components/store/src/store/session_agents/advance.rs`, `src/session_context_digest.rs`, `src/config/schema.rs`, `web/src/steward/**`, `web/src/contextBoundaries.ts` |
| **Slice 3 — Opt-in Claude participation + Claude safety gate** | Enables OVH Split Claude sessions to fail over away from Claude onto other OVH-split `jsonrpc_v1` Agents, and admits explicitly owner-listed Claude Agents under Guard A/B + OVH pin + zero-extra-traffic + 1-at-a-time concurrency + never-replay-uncertain rules. | Slice 2 + **Hub Sunset Stage 4** + **P2/P3 (`chg-qrmhf1`)** | `components/steward-rules/src/rules/claude_guard.rs`, `components/server-runtime/src/server/steward/claude_safety_tests.rs`, `plugins/claude-code/` (read-only signal wiring only if needed) |
| **Slice 4 — Auto-return, proactive headroom & warm/cold resume** | Adds opt-in `auto_when_recovered` with dwell/hysteresis, cache-only 95% `conserve_headroom` and warm vs cold retired-agent cache check (intervening delta digest vs rollover). | Slice 2 (Slice 3 for Claude) | `components/steward-rules/src/rules/return_policy.rs`, `components/server-runtime/src/server/steward/headroom.rs`, `src/session_context_digest.rs` |
| **Slice 5 — Cross-runtime-Machine same-workspace handoff** | Extends S1/S2 placement handoff so a Hawk/Falcon workspace on OVH Split `claude-code` can switch in place to colocated `codex`/`antigravity` on Hawk/Falcon (and back if opted in). | Slice 3 + **Hub Sunset Stages 7–8** | `components/wire/src/machine_protocol/session_agents.rs`, `components/machine/src/machine_broker/session_agents.rs`, `src/remote_runtime/session_agent_advance.rs`, `components/server-runtime/src/server/execution/sessions.rs` |
| **Slice 6 — Deterministic care rules (clean restart, rollover, goal mode, `owns`/evidence, reminder absorption)** | Adds pure Tier 5/6/7/8 deterministic rule modules (replacing Codex-only `delegation_goal.rs` loop and ad-hoc 2m/15m/30m reminder timers) with zero core state-machine edits. | Slice 2 | `components/steward-rules/src/rules/{clean_restart,context_health,goal_continue,owns_path_drift,status_evidence,reminders}.rs` |
| **Slice 7 — Optional Tier 8 Model Evaluator & `superagent` retirement** | Adds the single shared read-only non-Claude `ModelEvaluator` adapter and semantic rules (`PrematureStop`, `CompactionLostTask`), retiring `server/superagent/` and `hub_superagent.rs`. | Slice 6 | `components/steward-rules/src/rules/{premature_stop,compaction_lost_task}.rs`, `components/server-runtime/src/server/steward/model_eval.rs`, removal of `server/superagent/**` |

### Proof of extensibility: two later cases of different kinds (zero core edits)

To verify the general core is neither over-built for v1 nor hardcoded to quota
switching, trace adding two completely different later cases:

1. **Later Case A — Deterministic Delegation Rule (Tier 7):
   `Delegation::OwnsPathDrift` (leaving assigned files).**
   - **Added code:** one pure file
     `components/steward-rules/src/rules/owns_path_drift.rs` + 1 line
     registering it in `RULES` at `PriorityTier::BudgetsAndVerification` with
     `required_grant: VerifyDeterministic`.
   - **Evaluation:** On `TurnEnded`, compares `snap.dirty_and_committed_paths`
     against `snap.delegation_owns_globs`. If any path lies outside `owns`:
     first hit returns `Propose(Continue { prompt: "Out-of-scope edits in
     <paths>; revert or explain before completing.", ... })`; second hit (or
     `max_nudges` reached) returns `Propose(StopAndPark + Escalate(Parent,
     "owns_drift", paths))`.
   - **Core edits required:** **zero.** Snapshot, 9-tier arbitration, grant
     checks, causal-chain idempotency, K1/K2 queue dispatch and audit markers
     already exist.

2. **Later Case B — Model-Assisted Semantic Rule (Tier 8):
   `Behaviour::PrematureStop` (stopping after one batch before accepted scope,
   from `docs/superagent-usage-patterns-2026-11.md` Finding 1).**
   - **Added code:** one pure file
     `components/steward-rules/src/rules/premature_stop.rs` + 1 line
     registering it in `RULES` at `PriorityTier::GoalAndBehaviour` with
     `required_grant: ModelReviewBehaviour`.
   - **Evaluation:** First pass checks deterministic preconditions
     (`stop_reason == EndTurn`, idle, Tiers 0–7 clear, `evals_used < max_evals`)
     and returns `RequestModelEval(EvalSpec { schema: ScopeCompletionV1,
     packet: opening_goal + last_reply })`. The core runs the shared read-only
     non-Claude `ModelEvaluator` (cleanly returning `None` → `DoNothing` if out
     of quota). Second pass inspects the validated JSON verdict: if
     `incomplete_scope` with cited remaining items, returns
     `Propose(Escalate(Owner/Parent))` in `observe` mode or `Propose(Continue)`
     in `coordinate` mode; otherwise `NoMatch`.
   - **Core edits required:** **zero** (the single shared `ModelEvaluator`
     port handles every Tier 8 semantic rule). Safety floors, Claude
     isolation, anti-flap, budgets and `NeverGrantableCeiling` stay untouched.

### Rollback safety

All additions (`StewardProfileId` folder key, `steward` preference scope,
optional `agent_switched` fields, `steward:<session_id>` ledger actor) are
strictly additive. Setting `sessions.steward_enabled = false` halts all
automatic Steward actions immediately with zero state repair; switched sessions
remain standard S1/S2 multi-agent sessions.

## Delta

### ADDED req-ap5w01: General optional Session Steward uses a closed action loop and zero legacy Hub state

Session supervision is provided by an optional **Session Steward** composed of
a pure, I/O-free Rust rule crate (`components/steward-rules`) and a durable
ledger actor (`steward:<session_id>`) in `home.sqlite3`, adding zero fields to
`src/core` (`HubInner`) and zero new legacy main-Store tables. Typed lifecycle
signals build a read-only `SessionSnapshot` evaluated across a strict 9-tier
precedence ladder into a closed 8-action set (`DoNothing`, `Wait`, `Continue`,
`SwitchAgent`, `CompactOrRollover`, `RestartWorker`, `Escalate`,
`StopAndPark`). New care cases are added solely as `StewardRule` modules
without altering the core arbitrator, grant gate or K1/K2 executor.

- Verified-by: manual:planned for Slice 1/2 — pure-crate dependency ratchet (zero tokio/SQL/network/Hub imports) and multi-signal tier-precedence unit/property suite

### ADDED req-ap5w02: Deterministic core operates at zero model quota and gates any optional Model Evaluator

Tiers 0–7 (safety stops, host/placement floors, human-pending waits, dormancy,
account/capacity switching, clean crash recovery, context health and
budgets/deterministic verification) and all action execution consume zero LLM
tokens and zero Provider RPCs, continuing to classify, switch, park and arm
reset wakes even when every model is out of quota. Any Tier 8 Model Evaluator
is opt-in, strictly read-only, tool-less, non-Claude, schema-validated and
capped, degrades cleanly to `DoNothing`/`Escalate` when out of quota, and can
never execute actions or bypass compiled safety rules directly.

- Verified-by: manual:planned for Slice 1/2/7 — all-exhausted zero-quota property tests and Tier 8 evaluator quota-starvation fallback tests

### ADDED req-ap5w03: Owner grants are person-only, strictly scoped and capped by a compiled ceiling

Steward Profiles (`sp-<6-char>`) are person-only to create, edit or delete at
both HTTP and MCP boundaries (`owner_only_preference`, `req-a8k4mc`), defaulting
to Off globally, per folder (`DefaultKey::StewardProfileId`) and per session.
Effective Steward authority is always the intersection of owner effective
policy, explicit `StewardGrants` (`switch_agents`, `restart_on_clean_crash`,
`rollover_on_context`, `verify_deterministic`, `continue_goal`,
`model_review_behaviour`), parent sub-budget and a compiled
`NeverGrantableCeiling` forbidding permission approvals, unlisted spend, OAuth
logins, push/merge/deploy/publish, widening access/floors, replaying uncertain
effects or deleting sessions/worktrees. AI agents over MCP may only read state,
narrow their own session or attach an owner-approved delegable profile within
their remaining sub-budget.

- Verified-by: manual:planned for Slice 1/2 — HTTP/MCP caller-matrix tests, `NeverGrantableCeiling` refusal tests, sparse folder inheritance tests and live `sessions.steward_enabled` kill-switch tests

### ADDED req-ap5w04: Delegation keeps session_id as one stable identity with routed reports and monotonic sub-budgets

Delegated sessions may attach an optional Steward on their stable `session_id`
without introducing a second top-level supervisor entity (single-shot managed
calls keep creation-time Routes). Owner-only faults (permissions, elicitations,
`docs.present`, auth/account blocks, host alerts, uncertain effects) route
directly to the Owner without waking the Parent; task-level terminal outcomes,
budget/failover exhaustion and unresolved `owns` drift route to the Parent via
S3 `peer_notices`. A Steward supervises only its own session (no parent Steward
intervening inside a child), and every delegated Steward runs under a monotonic
server-enforced `StewardBudget` (`<=` parent's remaining budget) that never
resets across switches, restarts or rollovers.

- Verified-by: manual:planned for Slice 2/6 — nested parent+child Steward isolation tests, two-channel report-routing tests and monotonic budget-survival tests across switches and Controller restarts

### ADDED req-ap5w05: Claude accounts remain protected and strictly opt-in

Official Claude (`claude-code`, `matrix-pi-anthropic`) is never selected as an
automatic switch target unless the owner explicitly lists that Claude Agent in
the profile, is never selected as a Tier 8 Model Evaluator, and always passes
Guard A AND Guard B (`req-v2f001`), OVH host pin, `NoInet6Sockets`,
`StaticIpv4`, `NativePassthrough` and `NativeOwned` (`req-v2a102`,
`req-ev1a05`). Steward emits zero added background polls, probes or keepalives
to Anthropic, never increases per-account concurrency or prompt bursts, holds
Claude rate limits account-wide and never replays an uncertain Claude prompt.
Paid API-key Agents likewise require explicit listing and warning chips.

- Verified-by: manual:planned for Slice 1/3 — fake-OVH Claude safety suite asserting unchanged `PassthroughBaseline`, OVH desired set, zero extra Anthropic traffic and refusal of unlisted Claude/paid-API targets

### ADDED req-ap5w06: Structured signal normalization separates auto-handled cases from human-only stops

Signals across Antigravity, Codex, Claude Code, Matrix-Pi, DeepSeek, Grok,
Machine host resources, `child_capacity`, S3 `session_work` and `account_controls`
normalize into typed closed classifications without scraping raw model prose.
Pre-dispatch quota holds/exhaustion, `needs_reauth`, account
`VerificationRequired`/`LocationUnsupported`/`Suspended`, `model_retired` and
circuit-broken overload (3 consecutive failures in 10 min) may trigger
automatic switching; owner `Blocked`, `PolicyViolation`, uncertain effects
(`MayHaveSent`, `AbandonedUnknown`, `session_delivery_hold`,
`uncertain_effect`), `StopReason::Refusal`, bad inputs and ungranted actions
always stop or wait for a person.

- Verified-by: manual:planned for Slice 1/2 — recorded signal fixture matrix covering all 11 Providers and every Tier 0–7 fault class

### ADDED req-ap5w07: Capability-similar selection enforces floors and fails closed to ParkedAllExhausted

Fallback selection evaluates `candidates` in owner order through safety,
placement and split-execution floors, account/hold/circuit health, task trait
`avoid` filters and versioned Capability Bands (1–4 from `models/catalog.json`
or audited `models/routing.json`), never silently upgrading into gated tiers
(`claude-fable-*`, `gpt-6.3-astra` above `high`). Under `same_tier` only an
equal known band qualifies; under `allow_one_step_down` equal band precedes one
band lower; unmapped models fail closed. When no candidate qualifies, Steward
never picks an unlisted Agent or relaxes any floor: it enters
`ParkedAllExhausted` with per-candidate skip reasons, `earliest_reset_at_ms`
and at most one durable `Wake`.

- Verified-by: manual:planned for Slice 1/2 — `select_fallback` property tests and `score.ts --audit` band coverage tests

### ADDED req-ap5w08: Mutating actions run only while dormant, preserve S3 session work and stay at-most-once across crashes

`SwitchAgent`, `CompactOrRollover` and `RestartWorker` execute only when safe
and dormant (no active turn, tool permission/elicitation, claimed notice
dispatch, native background task, unknown worker pin, delivery hold or active
composer edit). S3 session-owned work, unclaimed queued prompts/notices,
durable approvals and drafts carry over intact on `session_id` and its
worktree. Each action commits a deterministic K1 `op_id` before any K2 effect,
drives S2/S1 recoverable `AdvanceSessionAgent` (`req-sg1a07`) and attaches a
bounded Turn-0 Handoff Digest (≤ 10 KiB UTF-8, or intervening delta on warm
switch-back) via `Carrier` CAS, preventing lost or duplicated prompts/notices
across crashes at every crash point.

- Verified-by: manual:planned for Slice 2/4 — crash-injection tests at all 6 crash points with active S3 work, queued prompts, drafts and concurrent notices

### ADDED req-ap5w09: Anti-flapping bounds, additive transcript markers and manual controls keep sessions predictable

Per-session automatic switching is capped at 3 switches in 30 min and 5 in 2
hours (breaching enters `PausedHumanRequired` until human reset). Default
`return_policy` is `manual`; opt-in `auto_when_recovered` requires hold expiry
plus headroom/time hysteresis and minimum dwell (≥ 1 turn and ≥ 5 min). Every
Steward action appends a clear transcript marker (extending S1's
`agent_switched` with optional additive metadata `initiator`, `ruleId`,
`grantUsed`, `reasonCode`, `stewardOpId`, `digestBytes`, `budgetAfter`). Owners
can pin any session or manually switch back in one click at any time.

- Verified-by: manual:planned for Slice 2/4 — randomized sequence fuzzing proving loop/flap freedom, hysteresis enforcement, S1-reader rollback compatibility and manual switch-back

### ADDED req-ap5w10: Steward consolidates overlapping partial supervisors and composes cleanly with multi-vendor Swarm

Steward calls existing foundational primitives (`QuotaHolds`, ledger `Wake`,
S2 `AdvanceSessionAgent`, `context_rollover`, S3 `peer_watches`/`peer_notices`,
low-level `crashed_drain` fences), leaves `automations`, `workflows` and
`EXECUTOR_CONTRACT_V4` intact, and absorbs Codex-only `delegation_goal` loops,
`superagent` coordination and ad-hoc 2m/15m/30m reminder timers as rule
modules. Future multi-vendor Swarm (`swarm:<id>`) retains multi-agent board and
roster coordination while attaching narrow per-member and coordinator Stewards
for vendor failover, clean restarts and `owns` checks.

- Verified-by: manual:planned for Slice 6/7 — retirement checks removing duplicate loops once absorbed and multi-vendor Swarm integration tests

### ADDED req-ap5w11: Desktop and mobile UI expose Steward grants, budgets, switch state and controls clearly

Clients display the active Steward Profile, grant summary and pin state on the
Agent chip, a non-blocking fallback bar (Desktop) or pill + bottom sheet
(Phone) showing remaining budgets, Switch Back, Pin and Turn Off controls,
expandable transcript markers with rule/grant attribution, and parked or
human-required banners with per-candidate skip reasons and manual options. Push
notifications fire only when Steward parks or requires human attention.

- Verified-by: manual:planned for Slice 1/2 — Desktop and mobile component tests covering primary, switched, parked, human-required, delegation-card and profile-editor warning states

## Verification

### Planned stage 2 verification suite

1. **General core & property tests (`components/steward-rules`):** 9-tier
   precedence resolution across conflicting simultaneous signals;
   `NeverGrantableCeiling` exhaustive refusal tests; monotonic sub-budget
   enforcement; all 11 failover fault kinds × effect certainty; capability-band
   selection and gated-tier refusal; OTP `3/30m, 5/2h` switch cap, circuit
   breaker `Closed → Open → Half-Open`, return hysteresis and pin; randomized
   sequence fuzzing proving zero flapping, zero unlisted targets and zero-quota
   parking with zero model calls.
2. **Provider & runtime signal fixtures:** recorded fixtures for Antigravity,
   Codex, Claude Code, Matrix-Pi, DeepSeek, Grok, `HostResources` disk/memory
   pressure, `child_capacity`, `session_delivery_hold`, `uncertain_effect` and
   `owns` git-diff drift.
3. **Crash & at-most-once integration tests:** kill/restart Controller at all 6
   crash points with queued prompts, drafts and active S3 managed calls,
   background commands, subagents, swarms, workflows, peer watches and durable
   approvals; assert zero dropped/duplicated prompts or notices, single marker
   and single `Carrier` digest attachment.
4. **Delegation & nesting tests:** parent + child both carrying Stewards
   verifying zero dueling interventions, Owner vs Parent two-channel report
   routing, `Waiting::ChildGone` detection, monotonic sub-budget preservation
   across switches/restarts and HTTP/MCP person-only profile enforcement.
5. **Claude safety gate (zero live Anthropic traffic):** fake OVH Machine test
   asserting unchanged `PassthroughBaseline`, unchanged OVH desired set, zero
   extra Anthropic requests across failures/wakes/restarts, refusal of unlisted
   Claude targets or Claude as Model Evaluator, refusal of uncertain Claude
   turn replay, and independent Hawk/Falcon local `machine-floor.toml` denial.
6. **UI, audit & rollback checks:** Desktop/Phone rendering tests,
   `score.ts --audit` for `capability_bands`, dependency check forbidding
   tokio/SQL/Hub in `components/steward-rules`, `just check-compact`, and
   older-reader rollback check on additive `agent_switched` markers.

- Verified-by: check:docs-index-check
- Verified-by: manual:stage 1 research & specification verified with `vasco spec check --base=origin/main --strict` (zero errors, zero new warnings) and `just docs-index-check`

## Open Questions

### Technical questions for the second model

1. **T1 — Same-account Antigravity quota-group switch (`claude_gpt` ↔ `gemini`):**
   Go through S2 `AdvanceSessionAgent` (uniform `session_agents`, telemetry
   attribution and `resumesNative`) or use a lighter in-agent model config
   change?
   *Recommendation:* Unify on S2 `AdvanceSessionAgent` so segments, cache
   attribution (`req-sg1a09`) and markers stay one path.
2. **T2 — Post-`MayHaveSent` 429 on non-Claude Providers:**
   Ever auto-forward a turn-level 429 onto a fallback if a non-Claude adapter
   attests zero dispatches/tools, or require 1-tap human confirmation for every
   post-handoff 429 (auto-forwarding only pre-dispatch holds and signed
   `not_dispatched` rejections)?
   *Recommendation:* Auto-forward only pre-dispatch holds and explicit
   `not_dispatched` receipts; require 1-tap confirmation after `MayHaveSent` so
   at-most-once has zero gray zone.
3. **T3 — Relaxing S1's `queue.is_empty()` check in S2:**
   Should S2 freeze queue drain/edits under the advance reservation while
   retaining unclaimed queued prompts and unclaimed S3 notices in place
   (refusing only `dispatch_pending`, `in_flight` or claimed notice attempts)?
   *Recommendation:* Yes — essential for pre-dispatch failover.
4. **T4 — Single `steward:<session_id>` actor vs folding into `session:<id>` after Hub Sunset Stage 7:**
   Should `steward:<session_id>` stay a separate sibling actor permanently
   (clean modularity, zero bloat in `session:<id>`) or fold into `session:<id>`
   once Stage 7 lands?
   *Recommendation:* Start as `steward:<session_id>` calling the pure
   `components/steward-rules` crate in Slice 2; keeping the rules pure makes
   either choice trivial once Stage 7 settles.
5. **T5 — OVH Split fallback in Slice 3 vs waiting for Slice 5 Cross-Runtime-Machine handoff:**
   For Hawk-workspace sessions running `claude-code` Split on OVH, use already-installed
   OVH-split `jsonrpc_v1` Agents in Slice 3, or require OVH Split ↔ Hawk
   Colocated handoff first?
   *Recommendation:* Use already-installed OVH-split Agents in Slice 3 without
   altering OVH's desired package set, then build Slice 5 after Hub Sunset
   Stages 7–8.
6. **T6 — `delegation_goal.rs` absorption timing:**
   Should Slice 6 retire Codex's native `_meta.cowboyGoal` loop completely in
   favor of Steward's Tier 8 `continue_goal` rule (same behaviour across all
   Providers and across switches), or keep native Codex goal mode as an
   in-turn fast path?
   *Recommendation:* Move goal-loop ownership into Steward in Slice 6 so one
   budget and one continuation engine survive switches across all Providers.
7. **T7 — Enforcing `owns` path drift on parallel delegated tasks:**
   Should Tier 7 `Delegation::OwnsPathDrift` check `git diff --name-only
   <base>..HEAD` + `git status --porcelain` on every `TurnEnd`, or only when
   the child emits a terminal `STATUS:`?
   *Recommendation:* Check on every `TurnEnd` (cheap local git metadata read)
   so drift is caught after one turn rather than after ten wasted turns.

### Product choices for the owner

1. **P1 — Product name:** Use **Session Steward** (UI: **Steward**,
   **Steward Profile**), **Care Policy**, **Warden**, or keep **Failover
   Profile** for v1 and rename when later care rules ship?
   *Recommendation:* **Session Steward** (UI: **Steward**) — avoids clashing
   with process `Supervisor` and legacy `Super-agent`, and fits the general
   scope from day one.
2. **P2 — Default for new/existing sessions:** Keep Steward **Off by default**
   until assigned at owner, folder or session level, or auto-enable a default
   non-Claude failover profile?
   *Recommendation:* **Off by default** — zero surprise switches; owner assigns
   one profile at owner or folder level when ready.
3. **P3 — Delegation identity ((a) vs (b)):** Confirm **(a)** — delegate to a
   `session_id` with an optional Steward (where cross-Machine replacement
   escalates back to the parent), rather than creating a separate top-level
   "Goal Supervisor" entity above sessions?
   *Recommendation:* **(a)** — one stable identity, worktree and transcript;
   less complexity during S3/S2/Hub sunset.
4. **P4 — Claude participation (Fixed Rule 1):**
   (a) May a Claude session auto-switch *away* from Claude when Claude quota is
   exhausted? *Recommendation:* **Yes** (Slice 3 — reduces Anthropic traffic).
   (b) May a non-Claude session auto-switch *onto* Claude when the owner
   explicitly adds a Claude Agent to a profile? *Recommendation:* **Opt-in only
   with warning chip**, never by default, and never for delegated children
   unless `allow_for_delegated_children` is explicitly enabled on that profile.
5. **P5 — Paid API keys as automatic targets:** Require an explicit per-profile
   warning/confirmation chip (and default `allow_for_delegated_children: false`)
   when adding any `billing == "api"` Agent?
   *Recommendation:* **Yes**, matching `chg-m084ea` `req-v2a106`.
6. **P6 — Default `capability_floor` and `return_policy`:** Default to
   **`same_tier`** (park and offer 1-click manual lower-tier switch) and
   **`manual`** return (preserve prompt cache)?
   *Recommendation:* **Yes** — both protect quality and cache; `allow_one_step_down`
   and `auto_when_recovered` stay selectable per profile.
7. **P7 — Tier 8 Model Evaluator (`observe` vs `coordinate`):** When Slice 7
   ships semantic behaviour rules (replacing `superagent`), should profiles
   default to **`observe`** (flag/escalate only) until proven accurate, before
   allowing opt-in **`coordinate`** (bounded `Continue` nudges)?
   *Recommendation:* **Yes** — default `observe`, opt-in `coordinate`, and keep
   zero model calls in Slices 1–6.
8. **P8 — Which Slice 6 deterministic care rule should come right after quota
   switching (Slice 2)?** Clean-crash restart, context rollover, cross-Provider
   goal continuation, or `owns`/evidence enforcement on delegated tasks?
   *Recommendation:* **`owns`/evidence verification + cross-Provider goal
   continuation** first, because both directly harden active delegation work
   with zero LLM cost.
