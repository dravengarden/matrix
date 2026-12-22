# General optional session Supervisor and automatic provider switching

## Context

Matrix sessions run long-lived coding and delegation tasks across multiple
Providers, Accounts, Machines and worktrees. Today, failure handling and
follow-through are split across eleven overlapping mechanisms (`goal mode`,
`superagent`, `peer_watches`/reminders, `account_controls`, `crashed_drain`,
`context_rollover`, `hub_wakeup`, `automations`, `Swarm`, `workflows` and
manual owner action), while hitting a quota limit still parks the session queue
(`chg-dn35k8` Decision 19) and forces creating a new session.

This specification designs Matrix's **general, optional Supervisor** (Pack
component `session-supervisor`, actor `supervisor:<session_id>`, no aliases),
centered directly on Matrix's **Actor ABI v1** (`chg-zvd8v2`) and **Hub Sunset**
(`chg-n24pzc` on `origin/matrix/hub-sunset-plan`), with **automatic Provider
switching** as its first shipped case. Wherever text could confuse it with
Matrix's existing worker-lifetime component (`src/supervisor.rs`,
`docs/architecture/03-supervisor.md`), this specification writes **process
supervisor** for the latter.

### Codebase foundations checked (`main` `b6a9099b2`)

1. **Actor runtime & ledger (`components/server-runtime/src/actor_runtime/`,
   `components/store/src/actor_ledger/`, `chg-zvd8v2`).**
   - `ActorRuntimeHost` (`mod.rs`, `turn.rs`) runs multiple Pack components
     side by side, each backed by its own Blue/Green `PoolSupervisor` running
     one pinned `workerd` process (`--multithreaded`, `globalOutbound = "none"`,
     `memoryMb = 1..=3584`, `live.rs:55-68`) with a `1 MiB` response cap
     (`workerd_executor.rs:21`).
   - `delivery.rs` + `delivery.sql` queue committed `messages`, `wakes` and
     `effect` reports into `deliveries`. `driver.rs` delivers up to `BATCH = 16`
     distinct actors in parallel (at most one entry per actor per batch),
     removes each entry in the same K1 transaction as the turn that consumes it,
     retries failures up to `MAX_ATTEMPTS = 10` (1 s → 5 min backoff) before
     parking that entry without blocking other actors, and **explicitly does not
     guarantee delivery order after a failure** (`req-ab5309`).
   - `scheduler.rs` runs registered `EffectHandlers` keyed by
     `(component, kind)` (up to `CONCURRENCY = 8`, `DEADLINE = 300s`). Every
     handler defaults to `sends_prompt() == true`, which `scheduler.rs:199-216`
     enforces as **strictly Class 3 (`Unverifiable`)**, executing **1 at a
     time** across the Home with **`PROMPT_SPACING = 30s`** (including 30 s
     after startup), and delivering one `{ type: "matrix.effect", payload: {
     effectId, kind, outcome: "unknown", result: null } }` if abandoned — never
     repeating an uncertain prompt.
   - `quota_actor.rs` (`COMPONENT = "quota-hold"`) already demonstrates a live
     TypeScript Pack policy actor (`quota:<account>`) fed asynchronously from
     the legacy Hub without delaying dispatch, with gap resynchronization
     (`repeat` / `restore`) and startup restore.
2. **Hub sunset (`chg-n24pzc` on `origin/matrix/hub-sunset-plan`).**
   - `session:<id>` becomes a **Rust actor** (pure crate, zero `workerd`
     dependency, 50 ms p99 user-command budget, 8 KiB target state) moved
     provider-by-provider in Stage 7, with **Claude sessions last in Stage 8**.
   - Low-rate, frequently changing policy domains (`quota:<account>`,
     `swarm:<id>`, `workflow:<id>`, `automation:<id>`, `experiment:<id>`) run
     as **TypeScript Packs**.
   - Hawk live traffic (7 days to 2026-12-22): **3 p50 / 9 p99 / 16 max**
     active sessions per minute; **2,386 turns in 7 days** (≤ 7 dispatches/min);
     `workerd` turn latency **2.05 ms p50 / 13 ms p99** single, **10.5 ms /
     160 ms** at 16 concurrent turns.
   - Stage 1 (`matrix/ledger-volume`) upgrades the ledger with Log-state
     emptying after 72 h, `"undeliverable"` instead of aborting commits when a
     message targets a deleted actor (`ledger.rs:413-421`), per-actor lanes and
     Rust actor slots.
3. **Session agents, S3 work, accounts, models & incidents.**
   - S1 (`specs/architecture/session-agents.md`) ships `session_agents`,
     `AgentAdvanceDriver`, `retain_split_binding` and `agent_switched`
     (`req-sg1a09`) on one `meta.machine_id`. **S3 (`chg-0hf36e`) Wave 1, 2A
     and 2B (`726e208db`, `e4e0f0adc`, `d34c8a92a`, `8660c8a2c`) have shipped
     on `main` (`b6a9099b2`)**: `session_work` view, admission locks, durable
     approvals, post-ACK wakeup arming and durable peer/wave/reminder notices
     are live. Only **S2** (`chg-y04py9`: in-place switch, Turn-0 digest,
     relaxing `queue.is_empty()`) remains unbuilt.
   - Official Claude (`claude-code`, `matrix-pi-anthropic`) stays pinned to OVH
     (`NoInet6Sockets`, `StaticIpv4`, `NativePassthrough`, `NativeOwned`,
     Guard A AND Guard B, `req-v2f001`, `req-v2a102`, `req-ev1a05`, `req-hs7a06`).
     Antigravity is bound by **`req-zvd62w`** (no automatic quota-driven
     switching or alternative-account fallback) and **`req-9d9b13`** (no
     unattended automation or automatic continuation loops).
   - Real incidents and constraints come from live Hawk Store counts
     (2026-12-22 11:02 UTC), ~5,496 commits since 2026-10-15 (~1,800
     reliability commits), `docs/claude-refusals.md`,
     `docs/claude-stream-recovery.md`, `docs/execution-connection-recovery.md`,
     `docs/uncertain-effect-recovery.md` (F1–F7, L1–L4),
     `docs/context-rollover.md`, `docs/superagent-patterns.md`,
     `docs/superagent-usage-patterns-2026-11.md`, `docs/sessions-delegate.md`,
     `child_capacity.rs` (8 active / 32 total) and `host_resources.rs`.

### External prior art (primary sources)

- **Erlang/OTP Supervisor Behaviour**
  ([Design Principles](https://www.erlang.org/doc/system/sup_princ.html),
  [`supervisor` manual](https://www.erlang.org/doc/apps/stdlib/supervisor.html)):
  separates deterministic supervision policy from worker execution with
  sliding-window restart intensity caps (`intensity` in `period` s) and
  `one_for_one` / `one_for_all` / `rest_for_one` child strategies.
- **Akka Supervision & Fault Tolerance**
  ([Supervision and Monitoring](https://doc.akka.io/docs/akka/current/general/supervision.html),
  [Akka Typed Fault Tolerance](https://doc.akka.io/docs/akka/current/typed/fault-tolerance.html)):
  parental supervision hierarchies rooted at a guardian with explicit
  directives (`Resume`, `Restart`, `Stop`, `Escalate`) and Akka Typed's shift
  from restart-by-default to **stop-by-default** unless wrapped.
- **Temporal Child Workflows**
  ([Child Workflows & `ParentClosePolicy`](https://docs.temporal.io/child-workflows)):
  durable parent-child execution trees with per-child close policies
  (`TERMINATE`, `REQUEST_CANCEL`, `ABANDON`) and `Continue-As-New` preserving
  running children across parent incarnations.
- **Hierarchical Multi-Agent Frameworks**
  ([LangGraph Supervisor (`langgraph-supervisor-py`)](https://github.com/langchain-ai/langgraph-supervisor-py),
  [Microsoft AutoGen Magentic-One](https://microsoft.github.io/autogen/stable/user-guide/agentchat-user-guide/magentic-one.html)):
  orchestrator/worker delegation and task/progress ledgers — instructive for
  what they omit: LLM-only orchestrators conflate planning with fault handling
  and fail when the orchestrator's own model runs out of quota.
- **Circuit Breaker Pattern**
  ([Martin Fowler](https://martinfowler.com/bliki/CircuitBreaker.html),
  [Resilience4j](https://resilience4j.readme.io/docs/circuitbreaker)):
  `Closed → Open → Half-Open` with bounded real-traffic probes (matching
  Matrix's `QuotaHolds` `probe_due`, `req-a8k4mg`).
- **Gateway Fallbacks**
  ([LiteLLM Routing](https://docs.litellm.ai/docs/routing),
  [LiteLLM Reliability](https://docs.litellm.ai/docs/proxy/reliability),
  [OpenRouter Fallbacks](https://openrouter.ai/docs/guides/routing/model-fallbacks),
  [Portkey](https://docs.portkey.ai/docs/product/ai-gateway/fallbacks),
  [Cloudflare AI Gateway](https://developers.cloudflare.com/ai-gateway/configuration/fallbacks/)):
  per-deployment cooldowns (`Retry-After`), opt-in ordered fallbacks, cache
  affinity, step audit metadata and pre-stream vs mid-stream failover safety.
- **Vendor error contracts, DeepSeek API & Anthropic policy**
  ([Anthropic Consumer Terms of Service](https://www.anthropic.com/legal/consumer-terms),
  [Anthropic Commercial Terms of Service](https://www.anthropic.com/legal/commercial-terms),
  [Anthropic Usage Policy (AUP)](https://www.anthropic.com/legal/aup),
  [Claude Code Legal & Compliance](https://code.claude.com/docs/en/legal-and-compliance),
  [Anthropic Refusals & Fallback](https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback),
  [Anthropic Errors](https://platform.claude.com/docs/en/api/errors),
  [Anthropic Rate Limits](https://platform.claude.com/docs/en/api/rate-limits),
  [DeepSeek API Pricing](https://api-docs.deepseek.com/quick_start/pricing/),
  [DeepSeek Rate Limits](https://api-docs.deepseek.com/quick_start/rate_limit/),
  [DeepSeek Error Codes](https://api-docs.deepseek.com/quick_start/error_codes/),
  [DeepSeek JSON Output](https://api-docs.deepseek.com/guides/json_mode/),
  [DeepSeek Context Caching](https://api-docs.deepseek.com/guides/kv_cache/),
  [DeepSeek Statuspage (`status.deepseek.com`)](https://status.deepseek.com),
  [OpenAI Errors](https://platform.openai.com/docs/guides/error-codes),
  [OpenAI Rate Limits](https://platform.openai.com/docs/guides/rate-limits),
  [Google Cloud Errors](https://cloud.google.com/apis/design/errors),
  [Gemini Troubleshooting](https://ai.google.dev/gemini-api/docs/troubleshooting)):
  separate quota/rate limits (`429`), overload (`529`/`503`), balance (`402`),
  auth (`401`/`403`), refusals, malformed JSON and context limits (`400`), and
  distinguish published terms & status histories from undocumented assumptions.

## Options & Trade-offs

### 1. Separate TypeScript Pack actor (`supervisor:<session_id>`) vs rules inside Rust `session:<id>`

**Strongest argument FOR putting Supervisor rules inside Rust `session:<id>`:**
- *Zero eventual-consistency gap:* `session:<id>` owns queue, in-flight prompt,
  dormancy, work leases and revision in one K1 SQLite transaction. In-session
  rules see exact state with zero message hops, zero stale-revision retries,
  zero dual-actor move/delete coordination and sub-millisecond pre-dispatch
  decisions.
- *Simpler Hub transition and fewer moving parts:* Just like `chg-n24pzc`
  Stage 2 extracts `session-rules` in Rust (called synchronously by Hub first,
  then `session:<id>`), Rust Supervisor rules would need no two-database sync, no
  `workerd` Pack slot and no Rust↔TS schema drift.

**Why separate TypeScript Pack (`supervisor:<session_id>`) + Rust safety gate in
`session:<id>` WINS:**
1. **Hot-deployable policy without Controller restarts (decisive):** Supervisor is
   explicitly a growing policy surface (quota switching, crash recovery, `owns`
   verification, goal continuation, semantic checks, Swarm care). Inside
   `session:<id>`, every new rule or threshold edit requires rebuilding and
   restarting `cowboy.service` (interrupting active WebSockets and running the
   full Controller/Claude release gate). As a TypeScript Pack, new rules ship
   via Blue/Green (`DeployActivator`, `req-ab5306`) in seconds with zero
   Controller restart and one-swap LKG rollback.
2. **Failure isolation and keeping `session:<id>` lean:** `session:<id>` carries
   ~25,000 lines of safety-critical state-machine code (`chg-n24pzc` Stage 2)
   with a 50 ms p99 user-command budget and 8 KiB target state. Isolating open
   cases, cooldowns, model-eval tracking and decision history in
   `supervisor:<session_id>` guarantees that a buggy, slow, parked or stopped
   Supervisor Pack leaves `session:<id>` behaving identically to today.
3. **Clean separation of policy vs hard invariants:** `session:<id>` (Rust) and
   `scheduler.rs` (Rust) still enforce **100% of safety invariants** (authority,
   `NeverGrantableCeiling`, dormancy, uncertain-effect fence, `PlacementFloor`,
   Claude Guard A+B, Class 3 prompt spacing). Policy agility lives in TS;
   non-negotiable safety stays compiled in Rust.
4. **Latency is negligible at turn boundaries:** 2–13 ms across two actors once
   per turn end or quota exhaustion is invisible beside 5–60 s LLM turns.

### 2. One actor per supervised session vs one Pack actor for all sessions (~1,200 sessions)

| Dimension | Option A: One `supervisor:<session_id>` per supervised session (**Chosen**) | Option B: One shared `supervisor:all` actor for all 1,200 sessions (**Rejected**) |
| --- | --- | --- |
| **Idle cost (1,200 sessions, ~3–16 active)** | Lazy-created only when Supervisor is attached. Even if all 1,200 attached: ~1–2 KiB/row ≈ **2.4 MiB** in `actors` (Log emptied after 72 h), **0 B V8 RAM**, **0 CPU**, **0 wakes** for idle sessions | Single state blob = ~1–2.4 MiB → **exceeds `workerd_executor.rs` `max_response_bytes = 1 MiB`!** Every single turn parses & rewrites all 1,200 sessions |
| **Concurrency & throughput** | `driver.rs` batches up to `BATCH = 16` actors concurrently (p50 2 ms / p99 13 ms per turn); zero cross-session CAS contention | `due_deliveries` (`delivery.rs:157`) delivers **at most 1 entry per actor per batch** → serializes the whole host single-file with constant `"stale revision"` retries |
| **Fault isolation** | One malformed session parks only its own delivery (`MAX_ATTEMPTS = 10`) | One bad session or growing map risks stalling or breaking all 1,200 sessions |
| **Lifecycle & deletion** | 1:1 with `session:<id>` trash/delete/restore tombstones and Log audit trail | Must hand-implement deletion/restore pruning inside one giant JSON blob |

**Companion singleton:** Pair per-session `supervisor:<session_id>` actors with
one tiny **`capacity`** Pack actor (~5–20 KiB total: active account/group
holds, short-lived 60 s switch leases, and only *currently parked* session IDs)
to coordinate multi-session spreading without ever holding all 1,200 sessions.

### 3. Product naming

- **Chosen (decided by owner):** **Supervisor** (UI: **Supervisor**,
  **Supervisor Profile**; Pack component: `session-supervisor`; actor ID:
  `supervisor:<session_id>`; no aliases). Matches the owner's own term directly.
- **Disambiguation:** Wherever text could confuse it with Matrix's existing
  worker-lifetime component (`src/supervisor.rs`,
  `docs/architecture/03-supervisor.md`), write **process supervisor** for that
  component (Layer 1). Legacy **Super-agent** (`src/core/hub_superagent.rs`) is
  absorbed and retired in Slice 6.

### 4. Delegation identity: (a) vs (b) vs (c)

Evaluated in full in **Section 2** and **Section 7**. **Chosen:** **(a)
`session_id` as the single stable identity** with an optional
`supervisor:<session_id>`, plus Parent re-delegation for cross-Machine/wedged-worktree
recovery.

## Core Invariants (Fixed Rules)

1. **Claude Account Ban Prevention (Hard Priority Above Availability, Speed &
   Convenience — OVH `claude-code` as Strictly Admitted Automatic Candidate),
   Antigravity Custody & Safety Flags.**
   - **Claude (`claude-code` on OVH) — Owner Decision & Section 4 (`C1`–`C10`):**
     Preventing a Claude account ban ranks **strictly above availability, speed
     and convenience**, while letting the owner use paid Claude quota rather
     than leaving it idle. **Owner decision:** `claude-code` on OVH **MAY be an
     automatic switch target** (both inbound and outbound) once Hub Sunset
     Stage 4's Claude migration safety checks pass (Slice 5, `C10`), enforced
     in Rust (`session:<id>`, shared per-account `ClaudeAccountGate` in
     `provider_accounts/controls` + `native_admission`, and `scheduler.rs`) by
     ten invariants (`C1`–`C10`): **only** the existing OVH `claude-code` path
     (byte-identical worker/launch/credentials/egress/identity, zero fallback
     route if OVH is offline, `C1`); deliver **only** the session's own waiting
     prompt + local handover digest **exactly once** when proven unsent (zero
     probes, warm-ups or uncertain resends, `C2`); **one shared Rust
     `ClaudeAccountGate` per account** keeping existing concurrency caps,
     serializing all inbound switches through **one fair FIFO queue** (1 at a
     time, spaced ≥ 60 s, max 6/h, ≥ 60 s post-reset/restart/release quiet
     window, zero waves, `C3`); **whole-account person-only holds** on
     high-risk signals (auth/verification/policy/anomalous 429/repeated refusal)
     while ordinary quota (`RateLimited` with known `resetsAt`) simply skips
     Claude (`C4`); **headroom reserve** from the existing 5-min collector
     (`five_hour ≤ 75%`, `seven_day ≤ 80%`, fresh ≤ 10 m, zero extra usage
     queries, `C5`); **zero** Claude-to-Claude account rotation (`C6`);
     **dormant outbound switch-away** from exhausted Claude sending **0 bytes**
     to Claude (local Rust digest, no final Claude summary, `C7`); **zero**
     retry or cross-Provider relay of safety refusals (`C8`); and **zero**
     supervisor-written `Continue`, `RestartWorker`, `CompactOrRollover` or
     `supervisor.model_eval` prompts to Claude at first (`C9`).
   - **Antigravity (`req-zvd62w`, `req-9d9b13`):** The living accounts contract
     **forbids automatic quota-driven account switching / alternative-account
     fallback (`req-zvd62w`) and automatic continuation loops (`req-9d9b13`)**
     on Antigravity. Supervisor MUST obey both verbatim (`record_only` / `suggest`
     / `Escalate` only for Antigravity) unless the owner explicitly amends
     those contracts (see §3.4; never design around them).
   - **Provider safety flags (`docs/claude-refusals.md`, `provider_refusal`,
     `provider safety flag on the content`):** Permanently **never retried and
     never automatically moved to another Provider** (always Tier 0 stop →
     person; repeated cross-session Claude refusals hold the whole Claude
     account under `C4`/`C8`).
2. **At-most-once delivery and dormancy.** `session:<id>` (Rust) rejects
   `SwitchAgent`, `CompactOrRollover` and `RestartWorker` unless dormant/safe
   (no running turn, tool permission, elicitation, claimed notice attempt,
   native background task, unknown worker pin, `MayHaveSent`/`AbandonedUnknown`
   or `session_delivery_hold`). No prompt or notice is ever lost or duplicated.
3. **No loops, no flapping, full owner control.** Bounded intensity caps
   (`3/30m`, `5/2h`), circuit breakers, return hysteresis and monotonic budgets
   prevent loops. Every action appends a clear transcript marker. The owner can
   disable Supervisor globally, per folder or per session, pin and switch back.
4. **Zero-quota resilience.** Tiers 0–7 and all core switching, spreading,
   parking and wake decisions use zero LLM tokens and zero Provider RPCs.
5. **No new legacy Hub state.** Durable Supervisor state lives solely in
   `home.sqlite3` actors (`supervisor:<session_id>`, `capacity`, `quota:<account>`).
   Zero new fields in `HubInner` and zero new legacy main-Store tables.
6. **Rust-enforced authority ceiling.** A TypeScript Pack can propose, never
   enforce or widen authority. `session:<id>` (Rust) and `scheduler.rs` (Rust)
   enforce owner grants, `NeverGrantableCeiling`, safety floors and Class 3
   prompt spacing independently of the Pack.

## 1. Actor System Design (Centrepiece)

### 1.1 Actor topology and responsibilities

```mermaid
flowchart TB
    subgraph RustCore["Rust Core & Actors (Safety Ceiling — works with Pack stopped)"]
        S["session:id (Rust actor)\nFacts, queue, dormancy, leases,\nclosed 6-command gate, floors"]
        P["session:parent (Rust actor)\nParent facts & S3 peer_notices"]
        SCHED["scheduler.rs (Rust K2)\nClass 3 prompt gate (1 at a time, 30s)\n& Hub bridge EffectHandlers (pre-Stage 7)"]
        DRV["driver.rs + home.sqlite3 (K1)\nAt-least-once deliveries & Wakes"]
    end

    subgraph TSPacks["TypeScript Packs (workerd, globalOutbound='none', Blue/Green)"]
        SUP["supervisor:session_id\nComponent: session-supervisor\nPolicy, open cases, timers, budgets"]
        CAP["capacity (singleton)\nComponent: quota-hold (or capacity)\n60s switch leases & staggered wakes"]
        QA["quota:account\nComponent: quota-hold\nPer-group holds & resets"]
    end

    S -- "lifecycle / refusal / cmd_result\n(K1 Message w/ ownerGen+sessionRev)" --> SUP
    SUP -- "6 closed commands\n(K1 Message w/ cmdOpId+expectedRev)" --> S
    SUP <-- "ReserveSwitchTarget / TargetReserved\nConfirm / Release / WatchAccounts" --> CAP
    QA -- "account_held / account_cleared\n(1 message to capacity, never 1200)" --> CAP
    SUP -- "supervisor.model_eval (Class 3)\n(and pre-Stage 7 Hub bridge Effects)" --> SCHED
    SCHED -- "matrix.effect\n(applied / not_applied / unknown)" --> SUP
    S -- "RecordEscalation(parent) → peer_notice" --> P
    SUP -. "durable Wake (matrix.wake)" .-> DRV
    DRV -. "due wake / message / effect" .-> SUP
```

| Actor / Component | Runs as | Owns | Never touches |
| --- | --- | --- | --- |
| `session:<id>` | Rust actor (`session` slot; Hub before Stage 7/8) | Authoritative session facts, queue, dormancy, work leases, agent segments, closed 6-command gate, Rust safety/authority/floor checks | Policy rule authoring, multi-session spreading, diagnostic LLM evals |
| `supervisor:<session_id>` | TypeScript Pack (`session-supervisor` component, lazy per opted-in session) | Chosen profile ref & version, cached session mirror `(ownerGen, sessionRev)`, open cases, switch/attempt history, active wakes, monotonic budgets, last decisions | Workers, Machines, SQLite/Store directly, credentials, other sessions directly |
| `capacity` | TypeScript Pack singleton (hosted in `quota-hold` or `capacity` component) | Account/group hold index, active 60 s switch leases, soft concurrency ceilings for non-Claude targets, currently-parked watch list, staggered wake release | Session transcripts, prompts, all 1,200 idle sessions, Claude per-account admission (owned by Rust `ClaudeAccountGate`) |
| `ClaudeAccountGate` | Rust Controller Account Control (`provider_accounts/controls` + `native_admission`) | Single shared per-account Claude admission owner: fair per-account FIFO queue, 1-at-a-time spaced inbound switches (≥ 60 s, ≤ 6/h), ≥ 60 s post-reset/restart/release quiet window (`C3`), cached headroom check (`≤ 75%` 5h / `≤ 80%` 7d, ≤ 10 m fresh, `C5`), unchanged concurrency ceiling, whole-account person-only holds (`C4`), zero rotation (`C6`) & migration safety gate (`C10`) | Policy rule authoring, non-Claude target spreading |
| `quota:<account>` | TypeScript Pack (`quota-hold` component, already live) | Per-account / per-group `QuotaHolds` & reset deadlines (`req-a8k4mg`) | Session subscriber lists (notifies `capacity` only) |
| `scheduler.rs` | Rust K2 host | Class 3 `supervisor.model_eval` (1 at a time, 30 s spacing, non-Claude, tool-less) and temporary pre-Stage 7 Hub bridge handlers | Policy rules |

### 1.2 Audit of the planner's 8 points against real code (and corrections)

Checking every point of the planner's proposal against `driver.rs`,
`scheduler.rs`, `turn.rs`, `delivery.rs`, `ledger.rs`, `quota_actor.rs`,
`chg-zvd8v2` and `chg-n24pzc` validates the core design and catches **six
concrete codebase realities** that must be handled explicitly:

1. **Cross-component first message bug (`delivery.rs:152-158`):** When an actor
   emits a `Message` to a recipient that does not yet exist in `actors`,
   `due_deliveries` currently falls back to `sc.component` (the **sender's**
   component!). If `session:<id>` (Rust `"session"`) sent the first message to
   an uncreated `supervisor:<id>`, `supervisor:<id>` would permanently bind to
   `"session"` instead of `"session-supervisor"`.
   *Fix:* (a) Create `supervisor:<id>` explicitly via a `supervisor.attach` turn on
   component `"session-supervisor"` when Supervisor is enabled (keeping unopted
   sessions at zero actor rows), AND (b) add actor-prefix → component routing
   (`supervisor:*` → `session-supervisor`, `quota:*` / `capacity` → `quota-hold`,
   `session:*` → `session`) in Hub Sunset Stage 1.
2. **`recipient deleted` aborts sender commit today (`ledger.rs:413-421`):**
   Today, emitting a message to a tombstoned actor aborts the sender's entire
   K1 transaction. Inter-actor `session:<id>` ↔ `supervisor:<id>` messaging
   therefore depends on Hub Sunset Stage 1 replacing `"recipient deleted"` with
   non-aborting `"undeliverable"` notification (already planned in
   `chg-n24pzc`).
3. **Effect results arrive as `matrix.effect`, not `matrix.message`
   (`driver.rs:73`):** The planner noted model-eval results return as a
   message; in Actor ABI v1 they return as `{ type: "matrix.effect", payload:
   { effectId, kind, outcome, result } }`. `scheduler.rs:199-216` already
   enforces Class 3 (`Unverifiable`), 1-at-a-time dispatch and `PROMPT_SPACING
   = 30s` whenever `sends_prompt() == true`.
4. **`quota:<account>` does not know which sessions use it
   (`quota_actor.rs`):** Instead of storing a 1,200-session subscriber table in
   `quota:<account>`, active sessions learn of exhaustion immediately from
   their own turn failure or pre-dispatch refusal, while `quota:<account>`
   emits one hold/clear message to **`capacity`**, which holds the tiny list of
   *currently parked* Supervisors and wakes them in staggered batches.
5. **Parent reports go to `session:<parent>`, not directly to
   `supervisor:<parent>`:** Because a parent's Supervisor is optional (and its Pack
   may be stopped), child escalations ALWAYS target `session:<parent>` (Rust,
   always present, owns S3 `peer_notices`), which records the durable fact and
   forwards `session.child_event` to `supervisor:<parent>` if attached.
6. **Pre-Stage 7 Hub sessions cannot receive ledger `Messages` directly:** If
   `supervisor:<id>` sent a K1 `Message` to `session:<id>` before Stage 7,
   `driver.rs` would instantiate a row in `actors` under `session:<id>` and
   collide with Stage 7's session import! Before Stage 7 (and Stage 8 for
   Claude), Supervisor dispatches commands to Hub-owned sessions through K2
   **Hub bridge Effects** (`supervisor.hub_command` Class 2 + `supervisor.hub_continue`
   Class 3), switching to direct K1 `Message` to `session:<id>` once the
   session moves to an actor (details in §1.5).

### 1.3 Shared V8 isolate and cost at 1,200 sessions

- **One shared `workerd` process per Pack component (`live.rs:55-68`):**
  Component `session-supervisor` runs one `workerd` process (`memoryMb = 64..128`,
  `--multithreaded`, `globalOutbound = "none"`), plus a temporary second
  candidate process during Blue/Green swaps.
- **Zero per-session isolate or RAM residency:** Every turn posts
  `{now_ms, snapshot, op_id, input}` over loopback HTTP and returns a JSON
  proposal. Between turns, an idle `supervisor:<session_id>` uses **0 bytes of V8
  memory** and **0 CPU**.
- **Stateless JS invariant:** Because all `supervisor:<session_id>` actors share
  one V8 isolate (potentially across multiple owners), the Pack MUST keep zero
  mutable state in module globals; every decision derives strictly from
  `snapshot.state`, `input`, and `now_ms` (audited by Pack lint/tests).
- **Scale math (1,200 sessions, 3 p50 / 16 max active):**
  - SQLite `actors` size (worst case, all 1,200 attached): ~2.4 MiB (~2 KiB per
    actor; bounded to ≤ 16 KiB hard limit per actor, old Log states emptied
    after 72 h per Stage 1).
  - Event rate: Hawk measures 2,386 turns / 7 days (≤ 7 dispatches/min). Even
    with 3–5 Supervisor turns per active session minute, total host load is < 1
    turn/s against `workerd`'s ~100–500 turns/s capacity.
  - `capacity` singleton state: ~5–20 KiB (typically ≤ 20 accounts + ≤ 20 active
    leases/parked watchers), well under the 1 MiB response ceiling.

### 1.4 Message & command contracts, 9-tier precedence and Model Evaluator

#### Inbound messages / inputs to `supervisor:<session_id>`

| Input type | Source | Key payload fields |
| --- | --- | --- |
| `supervisor.attach` / `supervisor.config` | Owner / Delegation ingress | `profileId`, `profileRev`, `grants`, `budget`, `parentSessionId?`, `treeRootSessionId`, `treeDepth`, `ownerGen`, `sessionRev`, `snapshot` |
| `session.turn_ended` | `session:<id>` / Hub adapter | `ownerGen`, `sessionRev`, `turnSeq`, `stopReason`, `errorClass`, `effectCertainty`, `dormant`, `statusFooter?`, `changedPaths?` |
| `session.dispatch_refused` | `session:<id>` / Hub adapter | `ownerGen`, `sessionRev`, `reason` (`quota_held` \| `auth_expired` \| `account_unavailable` \| `model_retired` \| `no_slot`), `accountId`, `group`, `resetAtMs?`, `dormant` |
| `session.lifecycle` | `session:<id>` / Hub adapter | `ownerGen`, `sessionRev`, `event` (`worker_crashed_clean` \| `worker_uncertain` \| `permission_pending` \| `permission_cleared` \| `machine_offline` \| `disk_or_mem_pressure` \| `context_limit` \| `agent_switched` \| `agent_switch_failed` \| `cleared` \| `trashed` \| `restored` \| `moved` \| `parent_replaced` \| `parent_deleted`) |
| `session.child_event` | `session:<id>` (parent) | `ownerGen`, `sessionRev`, `childSessionId`, `kind` (`finished` \| `escalated` \| `child_gone`), `status`, `reasonCode`, `sharedCauseKey?`, `unusedBudget?`, `summary` |
| `session.sync` | `session:<id>` / Hub adapter | `ownerGen`, `sessionRev`, full `SessionMirror` (sent on startup, gap recovery, move, or `stale` sync) |
| `session.command_result` | `session:<id>` (or `matrix.effect` pre-Stage 7) | `cmdOpId`, `status` (`accepted` \| `refused` \| `stale`), `reasonCode`, `ownerGen`, `currentSessionRev`, `snapshotDelta?` |
| `capacity.target_reserved` / `capacity.all_saturated` / `capacity.account_available` | `capacity` actor | `reqId`, `leaseId?`, `targetAgentId?`, `expiresAtMs?`, `earliestResetAtMs?`, `skipReasons?` |
| `owner.command` | Owner / narrow MCP | `cmd` (`pin` \| `unpin` \| `off` \| `reset` \| `manual_switch_back` \| `tighten_budget`) |
| `matrix.wake` | Ledger `Wake` | `atMs`, `payload: { kind, caseId, epoch }` |
| `matrix.effect` | Host `scheduler.rs` | `effectId`, `kind` (`supervisor.model_eval` \| `supervisor.hub_command` \| `supervisor.hub_continue`), `outcome` (`applied` \| `not_applied` \| `partially_applied` \| `unknown`), `result` |

#### Closed command set accepted by `session:<id>` (Rust — 6 commands)

Every command carries `{ cmdOpId, expectedOwnerGen, expectedSessionRev, ruleId,
grantUsed, reasonCode }`. `session:<id>` verifies owner, revision, dormancy,
authority, `NeverGrantableCeiling`, safety floors and Claude guards before
committing, and replies `accepted | refused | stale`.

| Command | Rust preconditions in `session:<id>` | Action taken by `session:<id>` |
| --- | --- | --- |
| `SwitchAgent { targetAgentId, leaseId?, mode, digestHint }` | Dormant, zero uncertain effects, `switch_agents` grant, target listed in profile, passes `PlacementFloor`/`SafetyFloor` & `ClaudeAccountGate` (`C1`–`C8`, `C10`: OVH `claude-code` only, proven-unsent waiting prompt, fair FIFO 1-at-a-time spaced, fresh headroom reserve, no high-risk hold, no Claude→Claude rotation, outbound 0-byte local digest, never safety-refused) | Reserves S2 advance (`cmdOpId`), drives `AdvanceSessionAgent`, writes additive `agent_switched` marker, retains queue & S3 work |
| `Continue { promptText, evidenceRef, causalChainId }` | Idle (`EndTurn`), queue unpaused, non-Claude (`C9` keeps Supervisor-written prompts OFF on Claude), `continue_goal` / `verify_deterministic` / `coordinate` grant, within budget | Enqueues 1 bounded prompt (deduped by `cmdOpId`/`causalChainId`); prompt send obeys Class 3 + 30 s spacing |
| `CompactOrRollover { mode: "compact" \| "rollover" }` | Dormant, zero uncertain effects, non-Claude (`C9` forbids auto `/compact` or Claude summary), `rollover_on_context` grant | Triggers deterministic Context Rollover (`context_rollover.rs`) or in-provider `/compact` |
| `RestartWorker { mode: "clean_recycle" }` | Pre-effect clean crash only (zero `MayHaveSent`/`UncertainEffect`, `crashed_drain` exit proven), non-Claude (`C9`), `restart_on_clean_crash` grant | Clears `failure_hold` once and recycles worker cleanly |
| `ParkSession { mode: "all_exhausted" \| "human_required", reasonCode, sharedCauseKey?, resetAtMs?, details }` | Always allowed (narrowing/safety) | Sets visible Supervisor park banner & status, emits deduplicated Owner push notification, pauses auto-drain |
| `RecordEscalation { target: "owner" \| "parent", severity, reasonCode, sharedCauseKey?, evidence }` | Always allowed (read/notify only) | `owner` → deduplicated Owner banner/push; `parent` → S3 `peer_notice` / `Message` to `session:<parent>` |

Plus 4 small messages from `supervisor:<session_id>` to `capacity`:
`ReserveSwitchTarget`, `ConfirmSwitch`, `ReleaseLease`, `WatchAccounts` (and
`UnwatchAccounts`).

#### 9-tier precedence ladder inside the Pack

When multiple facts/cases apply in one turn, the Pack evaluates registered
rules strictly from **Tier 0 down to Tier 8** and emits at most one mutating
command per evaluation cycle:

| Tier | Domain | Typical outcome |
| --- | --- | --- |
| **0** | Hard safety & uncertain-effect stops (`Blocked`, `PolicyViolation`, `MayHaveSent`/`AbandonedUnknown`/`uncertain_effect`, `revoking`, `Off`/`Pinned`) | `ParkSession(human_required)` + `RecordEscalation(owner)` (or no-op if `Off`/`Pinned`) |
| **1** | Host / placement / resource floor (workspace Machine offline, `below_disk_watermark`, low cgroup memory headroom, expired `egress_facts`) | Wait + `RecordEscalation(owner)` |
| **2** | Human-in-the-loop pending (tool permission, elicitation, `docs.present`, active composer `editing`, manual `queue_paused`) | Wait (+ bounded 2 m owner attention reminder) |
| **3** | Active native work / non-dormant guard (running turn, claimed notice dispatch, native background tasks, unknown worker pin) | No-op (defer mutating commands) |
| **4** | Account & capacity health (quota hold/exhaustion, `needs_reauth`, account hold, circuit-broken overload, `model_retired`, `conserve_headroom`, no slot) | `ReserveSwitchTarget` → `SwitchAgent`, or `ParkSession(all_exhausted)` + `Wake` |
| **5** | Runtime recovery (clean pre-effect crash, crash-loop limit, `Waiting::ChildGone`) | `RestartWorker` (capped) or `ParkSession` + `RecordEscalation` |
| **6** | Context health (`provider-context-limit`, failed compact, cold cache rollover) | `CompactOrRollover` or `RecordEscalation(owner)` |
| **7** | Budgets & deterministic verification (budget/deadline exceeded, missing `STATUS`, dirty tree/`EVIDENCE`, `owns` drift, orphaned completed S3 job) | `ParkSession` + `RecordEscalation(parent/owner)` or bounded `Continue` |
| **8** | Goal continuation & semantic behaviour (multi-turn goal loop, premature stop, compaction lost task, semantic asking-when-authorized) | Bounded `Continue` / `RecordEscalation` / no-op (only when Tiers 0–7 are clear) |

#### Class 3 Model Evaluator effect & safe no-answer behaviour

- Only Tier 8 rules with `model_review_behaviour` granted may reserve an effect
  `{ effectId: "eval:<session>:<turnSeq>:<ruleId>", class: "unverifiable",
  reservation: estMinor, payload: { kind: "supervisor.model_eval", judgeRoute,
  schemaVersion: 1, input: JudgeInputV1 } }` (see **Section 5** for the
  plain-HTTPS API evaluation, redaction and offline quality gate).
- Rust `EffectHandler` (`("session-supervisor", "supervisor.model_eval")`,
  `sends_prompt() == true`) calls a **stateless plain-HTTPS OpenAI-compatible
  JSON API** (reusing `doc_translation/openai_compat.rs` — zero agent worker
  subprocess, zero Machine slot, zero OAuth login) with: non-Claude vendor only
  (`deepseek/deepseek-flash` primary, optional secondary non-Claude API), zero
  tools, redacted `JudgeInputV1` ≤ 4 KiB, strict `JudgeOutputV1` (`max_tokens:
  256`, `temperature: 0`), 15 s HTTP / 25 s wall timeout (max 1 pre-body retry
  on `503`/`504`, 0 retries on `401`/`402`/`429`/schema error), per-session and
  K1/K2 `daily_budget_cap_minor` reservation/refund, 1-at-a-time dispatch and
  `PROMPT_SPACING = 30s` (`scheduler.rs`), and Class 3 never-repeat after
  `MayHaveSent`.
- When `matrix.effect` returns `outcome: "applied"` with a Rust-validated
  `JudgeOutputV1`, the Pack validates against graduation mode (`record_only` /
  `suggest` / `act`), grants and caps before proposing `DoNothing`,
  `RecordEscalation`, or (in `coordinate` mode only) capped `Continue`.
- **Safe decision when no answer comes:** If `outcome` is `"not_applied"`
  (401/402/429/outage/daily budget exhausted/invalid JSON), `"unknown"`
  (Controller crashed after `MayHaveSent` or timeout expired) — OR if a 60 s
  guard `Wake` fires first — the Pack closes the eval cleanly with `DoNothing`
  (or `RecordEscalation` in `observe` mode), **never guessing**, **never
  re-emitting** a second eval for that turn and never blocking Tiers 0–7.
- **Actions a model verdict may NEVER trigger (enforced in Rust):** approve
  permissions/elicitations/`docs.present`, spend unlisted money or pick
  unlisted/Claude/gated models, start OAuth logins, run `git push`/`merge`/
  deploy/publish/PR edits, widen grants/tools/`owns`/floors, override Tier 0
  stops or replay uncertain prompts, delete sessions/worktrees, or raise budgets.

### 1.5 Shipping before Hub Sunset Stage 7/8 (Two-Database Hub Adapter)

Today sessions live in the legacy Hub + main Store, moving to Rust actors in
Stage 7 (non-Claude) and Stage 8 (Claude). Supervisor ships **before** Stage 7 via
a small temporary adapter (`components/server-runtime/src/server/session_supervisor_hub_adapter.rs`,
deleted in Stage 11) following the proven `quota_actor.rs` pattern:

1. **Inbound (Hub → `supervisor:<session_id>`):** On turn end, pre-dispatch
   refusal, lifecycle/hold change or owner command for a Hub-owned session with
   Supervisor attached, the adapter posts the **exact same event payload** (`ownerGen
   = 0`, monotonic `sessionRev = hub_state_seq`) via `home.local_turn("supervisor:<id>",
   op_id = "hub-ev:<id>:<ownerGen>:<rev>:<kind>", payload)` on a bounded async
   channel — never holding the Hub lock and never blocking dispatch.
2. **Outbound (`supervisor:<session_id>` → Hub, zero collision with Stage 7):**
   While `state.sessionOwner === "hub"`, the Pack does **not** emit a K1
   `Message` to `session:<id>` (which would instantiate a premature `actors`
   row before Stage 7's import!). Instead it emits a K2 Effect handled by the
   adapter:
   - `("session-supervisor", "supervisor.hub_command")` — **Class 2 (`Authoritative`)**,
     `sends_prompt() == false`, for `SwitchAgent`, `CompactOrRollover`,
     `RestartWorker`, `ParkSession` and `RecordEscalation`.
   - `("session-supervisor", "supervisor.hub_continue")` — **Class 3 (`Unverifiable`)**,
     `sends_prompt() == true`, for `Continue` (so `scheduler.rs` enforces 30 s
     spacing and never-repeat even while Hub-owned!).
   When Stage 7/8 moves the session (`session.lifecycle(moved, owner: "actor",
   ownerGen: N)`), `supervisor:<session_id>` switches to direct K1 `Message` to
   `session:<id>`. Stage 11 deletes the adapter and unregisters both handlers.
3. **Finding lost messages across the two databases WITHOUT repeating an action:**
   - **Lost Hub → Ledger event (Controller crash after Hub commit, before
     `home.local_turn`):**
     - On Controller startup, on Pack recovery, and whenever `supervisor:<id>` sees
       a revision gap (`msg.sessionRev > lastSeenRev + 1`) or gets a `stale`
       reply, the adapter sends a full deterministic `session.sync` snapshot
       (current `ownerGen`, `sessionRev`, agent binding, dormancy, queue count,
       active holds, last executed `cmdOpId` watermarks) — identical to
       `quota_actor.rs::repeat`'s `resynced` restore.
     - `supervisor:<id>` updates its mirror only if `(ownerGen, sessionRev)` is
       newer, preserves its policy state/budgets/anti-flap history, and
       re-evaluates cleanly without re-sending already-settled `cmdOpId`s.
   - **Lost Ledger → Hub command or reply (Controller crash around Effect
     dispatch):**
     - The Hub executes each `cmdOpId` inside **one main-Store transaction**
       that also writes `(cmdOpId, canonical_reply)` to the existing
       `agent_api_operations` idempotency store (`req-g10003`, zero new legacy
       tables!) — and rejects if `expectedSessionRev` no longer matches.
     - If the Controller crashes **after** Hub commit but **before** K2 settles
       in `home.sqlite3`, on restart `scheduler.rs` calls `reconcile(cmdOpId)`
       on `supervisor.hub_command`: it reads the saved receipt from
       `agent_api_operations` and returns `Reconciled::Settled(saved_reply)` —
       settling K2 and reporting the exact result to `supervisor:<id>` **without
       repeating the Hub action**!
     - If the crash happened **before** Hub commit, `reconcile()` sees no
       receipt and returns `Reconciled::NotApplied` so Class 2 retries safely;
       Class 3 `supervisor.hub_continue` never retries on uncertainty (`unknown`),
       preventing duplicate prompts.

### 1.6 Ordering, duplicates, stale revisions and session lifecycle transitions

| Edge case | Concrete handling |
| --- | --- |
| **Out-of-order delivery (`req-ab5309`)** | Every session event carries `(ownerGen, sessionRev)`; `quota` events carry `controlRev`; `machine` events carry `observedAtMs`. `supervisor:<id>` ignores stale state updates where `(ownerGen, sessionRev) < (lastOwnerGen, lastSessionRev)`. `command_result` matches strictly by `cmdOpId`. |
| **Duplicate messages** | K1 `seen_ops(owner_scope, op_id, request_digest)` replays identical ledger deliveries before `workerd` runs; `supervisor:<id>` also retains a bounded ring (last 64) of `(ownerGen, sessionRev, kind)` and `settledCmdOpIds` to absorb cross-DB duplicates cleanly. |
| **Decision based on old revision (`stale`)** | `session:<id>` (or Hub adapter) rejects with `status: "stale", currentSessionRev, snapshotDelta`. `supervisor:<id>` releases any `capacity` lease, updates its mirror, does **not** burn switch/continue budget or anti-flap count, and re-evaluates against the fresh snapshot (capped at 2 stale retries per case). |
| **Hub ↔ Actor move while a case is open** | Active `Executing` commands hold a session work lease / advance reservation, so `chg-n24pzc`'s move waits until that command settles (never moving mid-switch). Dormant open cases (`ParkedAllExhausted`, `ActiveFallback`, pending `Wake`) survive the move: Core sends `session.lifecycle(moved, owner, ownerGen, sessionRev, snapshot)`, incrementing `ownerGen`. Any pre-move in-flight command fails `stale`, releases its lease, and Supervisor resumes seamlessly on the new owner (works identically for Actor → Hub rollback!). |
| **Fork (`session_fork`) while a case is open** | Open cases, active `capacity` lease, pending wakes and anti-flap window stay on `supervisor:<parent>`. The forked child starts fresh (`Idle`) inheriting only the profile binding (and sliced budget if delegated), never cloning open cases or pending commands. |
| **Clear (`clear_conversation`) while a case is open** | Refused while an advance reservation is actively executing; otherwise sends `session.lifecycle(cleared, sessionRev)`. `supervisor:<id>` cancels open cases/wakes, releases any `capacity` lease, resets goal turn count (interactive owner clear), and preserves profile binding, `pinned` flag and short-window anti-flap counters. |
| **Trash & Restore (`req-6d2x7a`) while a case is open** | `library` reserves the idle session; `session.lifecycle(trashed, trashEpoch)` puts `supervisor:<id>` into `SuspendedTrashed`, releases any `capacity` lease, unsubscribes from `capacity`, and ignores future wakes until `restored` resets to `Idle` + fresh sync. |
| **Permanent Delete / Purge (`req-6d2x7e`, `req-hs7a09`)** | `library` tombstones `supervisor:<id>` in the same deletion set as `session:<id>` and records both actor IDs in the external deleted-actor journal beside `home-epoch.json` (preventing restore resurrection). `drop_deleted` / `cancel_deleted` purge queued deliveries/wakes/effects; any held `capacity` lease expires in ≤ 60 s or on `"undeliverable"`. |

### 1.7 Pack upgrades and rollbacks while cases are open

- **Live Blue/Green upgrade (`req-ab5306`):** `DeployActivator` pre-warms the
  candidate `workerd` process for `session-supervisor`, verifies health, and flips
  routing via O(1) `ArcSwap`. In-flight turns drain on the old process (or
  safely re-evaluate up to `MAX_HANDOFFS = 3` on forced drain before K1 commit,
  `turn.rs:106-114`). Because 100% of state, open cases, pending wakes and K2
  effects live in `home.sqlite3`, zero open cases are lost.
- **Additive state contract (`schemaVersion: 1`):**
  - Core fields (`schemaVersion`, `policy`, `mirror`, `phase`, `openCommand`,
    `switchHistory`, `budgets`, `settledCmdOpIds`) are strictly additive.
  - Each rule keeps its private open-case state under `cases[ruleId]` and
    `ruleData[ruleId]`.
  - **Expand-then-contract:** Any core-field format change ships in two steps
    (Pack N reads old+new and becomes LKG; Pack N+1 writes new).
- **Safe rollback to an older Pack (`rollback_to_lkg`):**
  - An older Pack MUST preserve unrecognized keys under `cases` and `ruleData`
    untouched rather than throwing schema errors.
  - If an open case or `matrix.wake` belongs to a newer `ruleId` the older Pack
    does not know, the older Pack freezes that case cleanly and emits at most
    one `RecordEscalation(owner, "rule_paused_after_pack_rollback")` (or
    `DoNothing` for unknown wakes) — **never** throwing exceptions that would
    hit `driver.rs`'s `MAX_ATTEMPTS = 10` delivery park limit!
  - Verified by a mandatory forward/rollback serialization test in
    `contracts/actor-sdk-v1/`.

### 1.8 Full sequence: "Quota used up during delegated work" (with all crash points)

Scenario (respecting Claude's Stage 4 migration gate `C10` and Antigravity
`req-zvd62w` / `req-9d9b13` contracts): Parent `session:P` delegated task T to `session:C` (on
`codex-acct-1`, Astra Medium, `supervisor:C` attached with owner profile
`[codex-acct-1, matrix-pi-openai-1 (Band 3), deepseek-harness-1 (Band 2/3)]`,
`max_auto_switches = 2`). While 5 sibling sessions also lose `codex-acct-1`,
`session:C`'s queued Turn 5 hits `QuotaHolds` at `sessionRev = 14`.

```mermaid
sequenceDiagram
    participant Q as quota:codex-acct-1
    participant CAP as capacity
    participant SC as session:C (Rust)
    participant SUPC as supervisor:C (TS Pack)
    participant M as Machine (S2 Advance)
    participant SP as session:P (Parent)

    Q->>CAP: account_held(codex-acct-1, resetAtMs)
    SC->>SUPC: dispatch_refused(rev=14, quota_held, dormant=true) [CP1, CP2]
    Note over SUPC: Tier 0-3 clear; Tier 4 matches; filter floors + band -> [pi-openai, ds-harness] [CP3]
    SUPC->>CAP: ReserveSwitchTarget(reqId, [pi-openai, ds-harness]) + 90s Wake [CP4]
    Note over CAP: pi-openai took 3 leases; picks ds-harness and commits 60s lease-C-1
    CAP->>SUPC: TargetReserved(reqId, lease-C-1, ds-harness) [CP5]
    SUPC->>SC: SwitchAgent(cmdOpId=sw-C-1, expectedRev=14, ds-harness, lease-C-1) [CP6]
    Note over SC: Rust re-checks rev, dormancy, grants, floors, contract gates; reserves S2 advance
    SC->>SUPC: command_result(sw-C-1, accepted)
    SC->>M: AdvanceSessionAgent(sw-C-1, ds-harness) [CP7]
    M-->>SC: committed (agent_switched marker) [CP8]
    SC->>SUPC: lifecycle(agent_switched, rev=15)
    SC->>M: Dispatch Turn 5 once + <=10 KiB Turn-0 digest [CP9]
    SUPC->>CAP: ConfirmSwitch(lease-C-1)
    Note over SUPC: Routine switch silent to Parent; switches_used = 1/2
    M-->>SC: Turn 5 STATUS: done + EVIDENCE
    SC->>SP: S3 peer_notice (done, summary: switched=1)

    Note over SUPC,SP: Alt: if capacity replies AllSaturated(earliestResetAtMs):
    SUPC->>SC: ParkSession(all_exhausted) + RecordEscalation(parent) + 1 Wake [CP10]
    SC->>SP: S3 peer_notice (all_candidates_exhausted, resetAtMs)
```

| Crash point | Durable state on reopen | Recovery (zero lost / repeated actions) |
| --- | --- | --- |
| **CP1** Before `session:C` commits `dispatch_refused` | Turn 5 remains unclaimed in `session:C`'s durable queue (`req-hd4k8w`) | Queue scan re-hits `QuotaHolds` and emits `dispatch_refused`. Zero sends occurred. |
| **CP2** After `session:C` commits message, before `supervisor:C` runs | Delivery row sits in `deliveries` (pre-Stage 7: Hub gap triggers `session.sync` on startup) | `driver.rs` delivers once with stable `op_id`. |
| **CP3** Inside `workerd` before `supervisor:C` K1 commit | `deliveries` row still queued (`delivery.rs` removes only inside committing tx) | `driver.rs` retries pure evaluation once; zero state/messages committed. |
| **CP4** After `supervisor:C` commits `WaitingLease`, before `capacity` runs | `ReserveSwitchTarget` queued in `deliveries`; 90 s guard `Wake` armed | `driver.rs` delivers to `capacity`; `reqId` deduplicates any retry. |
| **CP5** After `capacity` commits 60 s `lease-C-1`, before `supervisor:C` consumes reply | `TargetReserved` in `deliveries` | Delivered on restart; if outage > 60 s, lease expires cleanly and 90 s `Wake` re-requests without leaking a slot. |
| **CP6** After `supervisor:C` commits `CommandSent(sw-C-1)`, before `session:C` / Hub commits | Message in `deliveries` (or pre-Stage 7 Class 2 `supervisor.hub_command` in `effects`) | Retried with same `cmdOpId`. Pre-Stage 7 `reconcile()` checks `agent_api_operations` so an already-committed Hub command is never repeated; if rev moved to 15, `stale` releases `lease-C-1` without burning budget. |
| **CP7** During S1/S2 `planned` / `stop_requested` / `machine_advanced` | S1 `session_agent_advances` + `restore_agent_advance_reservations` (`req-sg1a07`) | `AgentAdvanceDriver::drive(C, sw-C-1, Resume)` finishes forward to `committed` or aborts only on Machine pre-effect tombstone. Queue stays fenced. |
| **CP8** After S1 `committed`, before `supervisor:C` notified and Turn 5 sent | S1 row `committed`; single `agent_switched` marker written; Turn 5 still queued | `drive(..., Resume)` returns `Committed` idempotently; `session:C` notifies `supervisor:C`, releases fence, dispatches Turn 5 **once** with `Carrier` CAS digest. |
| **CP9** After Turn 5 reaches `MayHaveSent` on `ds-harness` | Prompt in K2 `MayHaveSent` / `AbandonedUnknown` (`req-ab5303`, `req-hs7a03`) | `session:C` emits `worker_uncertain` → `supervisor:C` Tier 0 parks (`human_required`) and escalates directly to **Owner** (never wakes Parent, never replays Turn 5). |
| **CP10** While `ParkedAllExhausted` with armed `Wake` | `wakes` row `matrix.wake.<epoch>.<id>` + `WatchAccounts` on `capacity` | Fires once after restart (or restore epoch bump); re-evaluates with zero synthetic probes and resumes through `capacity` staggered release. |

## 2. Is This a Supervisor Tree?

**Short answer: Yes in structure and escalation path; No in restart semantics.**

Matrix uses a **two-layer, domain-adapted supervision tree**:
- **Layer 1 — Always-on Process Supervision (Rust Core & Machine):** the
  existing **process supervisor** (`src/supervisor.rs`,
  `docs/architecture/03-supervisor.md`), `crashed_drain`, `worker_execution.rs`
  replay, `child_capacity` and `DeployActivator` Blue/Green pools. Always on,
  deterministic, owns worker process life, exit proofs, cgroup caps and
  transport reconnects.
- **Layer 2 — Optional Task Supervision Tree (Delegation Tree +
  `supervisor:<session_id>` Pack actors):** Rooted at the **Owner** (equivalent to
  Akka's root guardian). The delegation hierarchy IS the supervision tree: a
  task fault is handled at the nearest attached `supervisor:<session_id>` within
  its grants and budget, and escalates upward along authoritative parent links
  when unresolved — skipping sessions without a Supervisor straight up to the next
  supervising ancestor and ultimately to the Owner.

### Check and refinement of the planner's view

The planner's model holds, with **two explicit refinements**:
1. **Owner-only faults jump straight to the root (Owner):** Tool permissions,
   elicitations, `docs.present`, account `needs_reauth`/`Blocked`/`PolicyViolation`,
   host disk/memory/offline alerts and `UncertainEffect` (`MayHaveSent` /
   `AbandonedUnknown`) bypass intermediate parent sessions and Supervisors so
   human-only interruptions never burn parent tokens.
2. **Unsupervised child → parent's Supervisor acts at the parent's level:** When a
   child session `session:C` has **no** attached Supervisor and fails, `session:C`
   emits its terminal/parked S3 `peer_notice` to `session:P`, which forwards
   `session.child_event` to `supervisor:P`. `supervisor:P` handles it **at P's level**
   (waking `session:P` once or escalating to P's parent/Owner) — it **never**
   reaches into `session:C` to mutate C directly. To switch C in place, P
   attaches an owner-approved Supervisor profile to C at creation.

### What transfers from OTP / Akka / Temporal — and what does NOT

| Concept | Origin | In Matrix |
| --- | --- | --- |
| **Worker vs supervisor separation** | Erlang/OTP, Akka | **Adopted:** `session:<id>` executes turns/work; `supervisor:<id>` owns fault policy; Layer 1 process supervision stays separate from Layer 2 task supervision. |
| **Sliding-window intensity cap → escalate** | Erlang/OTP (`intensity`/`period`) | **Adopted:** 3 switches/30 m, 5/2 h; 2 clean restarts/10 m; 3 transient fails/10 m → escalate upward instead of looping. |
| **Stop-by-default & per-child strategy** | Akka Typed, Temporal `ParentClosePolicy` | **Adopted:** Supervisor is Off by default; unknown/uncertain faults stop/park; each child gets its own optional Supervisor profile, budget slice and close behaviour. |
| **`Continue-As-New` preserves children** | Temporal | **Adopted:** Parent S2 `SwitchAgent` and Replace (`req-6d2x7r`) keep running children undisturbed. |
| **"Let it crash" / clean-state restart** | Erlang/OTP, Akka Classic | **Rejected:** Coding sessions carry conversation history, mutable git worktrees and non-idempotent tool effects; replaying a prompt can corrupt files or cost money, retrying an empty account fails again, and many faults are progress/semantic rather than crashes. Directives are **Switch, Wait, Continue, Compact/Rollover, Clean-Recycle (pre-effect only), Escalate, Park/Stop** — never blind restart. |

### `one_for_one`, `rest_for_one` and `one_for_all` for delegated work

Because sibling coding sessions own distinct git worktrees and paid work,
Matrix **never** performs OTP's automatic "kill and restart all siblings":

| OTP strategy | Meaning in Matrix delegated work | Automatic? |
| --- | --- | --- |
| **`one_for_one` (Default)** | One child hits quota, crashes or blocks; **only that child** switches, waits, continues or parks. Parallel siblings keep running untouched. | **Yes (default)** in per-session `supervisor:<child>`. |
| **`rest_for_one` (Sequential pipeline A → B → C)** | Never wipes running worktrees. Means **dependency-gated pause**: if upstream A fails permanently or changes its output contract, unstarted downstream tasks B and C are held/not dispatched (and already-running dependents are notified via Parent rather than killed mid-edit). | **Pause unstarted downstream only** (in `swarm:<id>` task DAG `blocked_by`, `workflow:<id>` stages, or Parent wave gating). |
| **`one_for_all` (Atomic tightly-coupled wave)** | Never restarts siblings. Means **opt-in fail-fast wave pause**: if one critical member hits terminal `blocked`/`budget_exceeded`/`uncertain_effect`, Parent / `swarm:<id>` / `workflow:<id>` stops queueing *new* turns on remaining wave members to stop wasting quota, leaves worktrees intact, and escalates to Parent/Owner. | **Opt-in wave flag only** (`pause_siblings_on_terminal_failure`); never automatic in `supervisor:<child>`. |

### What happens to children when their parent changes state

| Parent `session:P` event | Effect on children (`session:C`, S3 `call:<id>`, `task:<id>`, `swarm`, `workflow`) |
| --- | --- |
| **Switched in place (`SwitchAgent`)** | **Unaffected — keep running** (Temporal `Continue-As-New`). S3 watches, notices and durable approvals stay keyed to `session:P`'s `session_id` and deliver once to the new Agent. |
| **Out of quota / `ParkedAllExhausted`** | **Keep running** (especially on other Accounts/Providers). Child completion/escalation notices queue durably in S3 `peer_notices` and deliver when `session:P` switches or resets. |
| **Replaced (`Continue in new agent`, `req-6d2x7r`)** | **Keep running; re-homed automatically** to the live continuation via `Continuations::successor` (`src/core/session_parent.rs:146-180`). |
| **Stopped / mid-turn cancel** | **Keep running by default** (except native CLI subagents tied to the killed worker, explicit "Stop children" action, or Plan-mode transition per `subagents/cancel.rs:60`). |
| **Cleared (`clear_conversation`)** | **Active delegated children are NOT auto-killed**; UI warns of active children, `supervisor:P` clears its own open cases, S3 watches stay unless explicitly cancelled. |
| **Trashed (`req-6d2x7a`–`7c`)** | **Atomic idle-only refusal (`req-6d2x7b`):** any working child/call/task/workflow refuses the whole Trash batch. Once idle, sidebar descendants Trash atomically (`req-6d2x7c`) and their Supervisors enter `SuspendedTrashed`. |
| **Permanently deleted / purged (`req-6d2x7e`)** | Batch members delete **children first, root last**, tombstoning each `supervisor:<id>` alongside `session:<id>`. Direct single-row parent delete triggers the Orphan policy below. |

### Shared-cause failures across many branches (e.g. an account runs out)

A pure vertical tree would turn one exhausted account shared by 8 branches into
8 escalation storms and 8 collisions on one fallback account. Matrix solves
this by pairing the vertical **delegation tree** with the horizontal
**`quota:<account>` → `capacity` resource layer**:
1. **Single authoritative hold:** The first refusal records the hold once in
   `quota:<account>` and notifies singleton `capacity` once.
2. **Coordinated spreading & single Claude fair queue:** Each affected
   `supervisor:<node>` asks `capacity` for a 60 s `SwitchLease` over non-Claude
   targets, while any branch targeting OVH `claude-code` enters Rust
   `ClaudeAccountGate`'s **one shared per-account fair FIFO queue** (admitted
   1 at a time, ≥ 60 s spaced, max 6/h, headroom-gated, zero waves under
   `C3`/`C5`).
3. **Alert coalescing (`sharedCauseKey`):** Clean switches stay silent to
   parents. When multiple branches park on the same `sharedCauseKey` (e.g.
   `account:<id>:<group>` or `machine:<id>`), `supervisor:P` coalesces sibling
   notices sharing that key into one summary ("`codex-acct-1` exhausted until
   15:00 — P and 4 children parked"), and the Owner notification edge emits
   **at most ONE push alert per `(owner, sharedCauseKey, hold_epoch)`**.
4. **Staggered recovery:** On hold expiry/clear, `capacity` wakes parked
   branches in staggered order rather than releasing a multi-branch stampede.

### Tree-wide limits (preventing retry multiplication)

To ensure a depth-3 tree can never multiply retries ($3 \times 3 \times 3 = 27$):
1. **Hard depth cap (`0..=3`):** `Owner → Depth 0 Root Session → Depth 1
   Delegated Executor / Swarm Coordinator → Depth 2 Sub-task / Swarm Member`
   (aligned with Swarm's depth-2 hierarchy and `child_capacity.rs` `8 active /
   32 total`). Creation beyond depth 3 is rejected (`max_delegation_depth_exceeded`).
2. **Single-handler non-amplification:** Once a child's `supervisor:C` exhausts
   its local attempts and escalates (`switch_limit_reached`, `crash_loop`,
   `budget_exceeded`), that escalation is terminal for that child. `supervisor:P`
   never retries the failed child automatically; it may wake `session:P` at
   most once (charged to P's `max_continues`) or escalate to Owner. Across
   planner re-delegations, `task_attempt` caps total retries of one `task_id`
   at **2** across the whole tree.
3. **Tree-wide monotonic budget escrow (`TreeBudget`):** Every root session
   sets a tree ceiling (`tree_max_turns`, `tree_max_auto_switches` default 10/2h,
   `tree_max_continues`, `tree_max_evals`, `tree_deadline_at_ms`,
   `tree_max_estimated_usd`). Delegating to child C **subtracts (escrows)** C's
   `SupervisorBudget` from P's remaining allowance; when C finishes, unused
   remainder returns to P via `session.child_event(unusedBudget)`. At every
   moment across the entire tree, `sum(spent + reserved) <= Root Budget`.

### Orphans

- **Parent Replaced (`req-6d2x7r`):** Not an orphan — work and escalations
  re-home automatically to the live continuation.
- **Parent Force-Deleted / Purged / Lost in Restore (`"undeliverable"` or
  `parent_deleted`):**
  - Ephemeral managed calls (`call:<id>`) and non-worktree subagents cancel
    cleanly (`TERMINATE` / `REQUEST_CANCEL`).
  - Worktree-owning delegated sessions (`session:C` with a git branch/commits)
    are **never killed mid-turn and never auto-deleted**. Instead, `supervisor:C`
    **adopts escalation to Owner (Root)**, disables autonomous `continue_goal`
    and `coordinate` nudges (letting any in-flight turn finish, or parking
    immediately if idle), and displays an **Orphaned task** banner to the Owner
    (*Adopt as top-level session* or *Trash*).
- **Child Restored Independently while Parent is Trashed (`req-6d2x7d`):**
  Re-homes escalation to the nearest live authoritative ancestor (or Owner).

### Tree links: authoritative delegation links, never sidebar presentation

Matrix already separates two parent graphs (`src/core/session_parent.rs:1-125`):
- **Use existing authoritative links (no parallel mutable tree):**
  `delegation_task:<child>` (`DELEGATION_TASK_PREFIX` → `planner`),
  `session_created_by` / `session_spawned_from`, `subagent_sessions.parent_session_id`,
  `swarms.coordinator_session_id`, `workflows.parent_session_id`, resolved
  through `req-6d2x7r` Replace continuations.
- **NEVER use presentation-only sidebar links:** `sidebar_parent_id`,
  `sidebar_detached`, folder moves and user-initiated interactive `forked_from`.
  Detaching a delegated child in the sidebar never breaks its escalation path
  or escapes its tree budget; placing unrelated sessions in one folder never
  couples their supervision.
- `supervisor:<session_id>` stores only immutable `treeRootSessionId` and
  `treeDepth` (`0..=3`) for O(1) budget/depth checks without walking parent
  chains at runtime.

## 3. Evidence from Past Problems (Hawk Live Counts & Git History)

Before admitting rules into Supervisor, every problem family observed on
Hawk (live Store counts as of **2026-12-22 11:02 UTC** across 1,264 sessions
and 6,129 turn ends over 45 days, plus ~5,496 commits since 2026-10-15 and the
incident docs) is audited against real root fixes and strict admission gates.
**Key headline from live data:** under **0.4%** of turns (21 of 6,129) ended
with an error; most historical incident spikes were Matrix bugs already fixed
at the root; and by far the largest real standstill (**118 short "continue /
status" prompts** after a normal `EndTurn`, median 10 min, p90 186 min) had
**no error at all**.

### 3.1 Problem families from Hawk data & git history

*(Counts from separate tables are never added across overlapping classes;
"recovered" only records that the session later ran again.)*

| Problem family | Frequency & last seen | Standstill | Resolved by | Fixed at root? | Certainty |
| --- | --- | --- | --- | --- | --- |
| **F1. Normal turn end → short "continue / status"** | **118 / 134** short prompts in 45 d (67 Antigravity, 51 Claude Code; +9 after `Cancelled`, 3 after crash) | **Median 10 m, p90 186 m** | Person (or peer agent) | No (workflow/model boundary; `superagent` piloted 11-07, unused) | **Low** (counts cannot separate early stop vs decision wait vs status ask) |
| **F2. Quota exhaustion & rate limits (incl. Claude/Codex gap)** | Visible: `Antigravity rate_limited` 7 (6 sess, 12-19); all-time `resource_exhaustion` 12. **Hidden gap:** Claude & Codex 429s barely entered `runtime_incidents` (see below) | Minutes to 5 h / weekly reset | Person (manual model/session switch or wait); `QuotaHold` live 12-22 | **No** (external limit; Codex/Claude 429 normalization still missing at root) | **High** (Antigravity/collectors); **Low–Med** (historical Claude/Codex rate) |
| **F3. Permission waits & refusal noise** | **185** answered permissions in 45 d; `waiting for permission (command refused)` 106 (all **1 sess**, 12-04) | **Median 104 s, p90 20 m** | Person (governance) | Permission wait is intended; 106-in-1-sess caller retry storm needs root throttling | **High** |
| **F4. Controller restarts & disconnects around handoff** | `turn cut off by restart` **64** (56 sess, 64 rec, **12-22**); `dropped unresolved → draft` 21 (12-13); `disconnected before handoff → queue` 21 (12-15); all-time `runtime_interruption` 258, `transport_failure` 221 | 20–40 s reconnect; then **indefinite** for cut-off/draft turns until person checks | Core (`before handoff`, `546975232` durable idle dispatch) + Person (cut-off/drafts) | **Partial** (`546975232`, L3, `chunks-v1`/`zlib-v1`); Controller deploys still cut turns (`12-22`); Hub Sunset Stage 6 (`D` + inbox) open | **High** |
| **F5. Uncertain target execution effects** | `process/terminate` 48 (11-29) + `start` 25 (11-30) + `read` 18 (11-29) = **91** | Indefinite until owner ack | Person (ack); eliminated at root for F1/F3 | **Largely fixed** by L1 + L1b (11-23) + L3 (**0 in December**); L1c drain & L2 receipts open (`docs/uncertain-effect-recovery.md`) | **High** |
| **F6. Unexplained / silent worker crashes & exits** | `runtime crashed without diagnostic detail` **27** (17 sess, 23 rec, **12-22**); `SIGTERM` 13 (12-13); `broken pipe` 4 (12-15); 45 d `Crashed` **66**, `Interrupted` 12; all-time `session_restore_timeout` 38 | Minutes to hours (blocked by `failure_hold` until Reload `afd35afa1`) | Person (23/27 later ran again) | **Partial** (`5572d6d81` fixed hibernation broken pipe; `fb9c90461` fixed shutdown). **`detail: None` (`background_jobs.rs:277`) is a missing root fix!** | **Medium** (missing detail hides clean vs OOM vs mid-turn crash) |
| **F7. Antigravity backend warnings & step failures** | `ended turn after backend warning` **10** (8 sess, **12-21**, 10/21 of 45 d turn errors); `404` 10 (12-02); `unknown_refusal` 9 (11-28); `400` 4 (12-13) | Minutes to hours until user retries | Person (`proxy.mjs:4881` asks user to retry) | **Partial** (`85a98aa17` 12-18 fixed Google transport blips in-turn; 404/`unknown_refusal` stopped). Unparsed backend warnings still hit **12-21** | **High** |
| **F8. Historical lifecycle / adoption / purge / MCP config bugs** | `remote env stop unconfirmed` 75 (11-17); `subscription cannot change through adoption` 57 (12-16); `purge in progress` 49 (12-10); `recovery admission denied` 32 (12-11); `Codex mcp_servers.matrix` 12 (12-07) | Blocked session start/delete | Root code fixes | **Yes** (`accd92040`, `e99e8b4c1`, `06c4e69e0`, `50407843f`, `7f9cbb1e5`, `24ff663f9`; zero recent occurrences) | **High** |
| **F9. Provider auth / credentials expired** | `Claude Code credentials expired, reconnect` **36** (only **2 sess**, 12-06); managed call `authentication_required` 1 | Until owner signs in (36× repeat noise on 2 sess) | Person (OAuth sign-in) | **Partial** (`4f14f8634`, `3fab27f67`); missing root `needs_reauth` latch to stop repeat noise | **High** |
| **F10. Provider safety flags & classifier refusals** | `provider safety flag on content` **3** (3 sess, **12-20**); all-time `provider_refusal` 4 | Permanent for that prompt/thread (`docs/claude-refusals.md`: 11/12 follow-ups refused) | Person (reword or new session) | Core hold fixed (`docs/claude-refusals.md`); upstream classifier external | **High** |
| **F11. Workspace / environment prep failures** | `workspace could not be prepared` **3** (2 sess, **12-21**); managed calls `environment_unavailable` 3, `snapshot_unavailable` 2 | Until git/Machine fixed | Core (bounded Prepare retry) + Person | Core transient Prepare retry exists (`docs/execution-connection-recovery.md`) | **High** |
| **F12. Managed-call policy, config & output failures** | Since 12-01 (729 ok / 45 fail / 6 cancel): `policy_refused` 15, `configuration_unconfirmed` 7, **`no code` 6**, `structured_output_invalid` 3, `provider_unavailable` 2, `child_crashed` 2 | Minutes (parent notified) | Calling planner / Person | `policy_refused` & `configuration_unconfirmed` are **correct enforcement**; **`no code` (6) is a missing root fix** | **High** |
| **F13. Delegation notice edge cases** | Since 12-01: 501 consumed; **8 `turn_not_completed`**, 2 `handed_off`, 1 `owner_withdrawn` | Minutes to hours if parent unaware | Parent / Person | S3 Wave 2B (`d34c8a92a`) shipped durable notices; structured `STATUS`/`owns` check still missing | **High** |
| **F14. Background commands** | 12 completed, **20 failed** (ordinary non-zero exit), 3 interrupted (unit exited), 2 SIGTERM, 1 stopped | Short | Agent (20 normal test fails) / Person (3 unit exits) | Normal exit != 0 is work, not an incident; S3 delivers unit-exit status | **High** |

**Why Claude & Codex quota exhaustion was barely visible in `runtime_incidents`
(Known Gap diagnosis from code):**
- **Claude Code:** Under `CLAUDE_CODE_RETRY_WATCHDOG=1`
  (`docs/claude-stream-recovery.md`), short 429s (≤ 15 min) sleep silently
  inside the turn and finish `EndTurn`; longer 429s trigger
  `BackoffVerdict::Hopeless` (`src/acp.rs:3763-3874`), which cancels the turn
  with human-readable text while keeping the session `Running` (not
  `Status::Crashed`), or emit an ordinary assistant limit message — so neither
  path wrote a `runtime_incidents` row or fed `account_controls`. Proactive
  limits lived only in `usage.js` collector snapshots (`five_hour`,
  `seven_day`).
- **Codex:** `plugins/codex/provider.json` only has an `error_rule` for
  `serverOverloaded`, not `429`/usage limits; exhaustion appeared only in
  `account/rateLimits/read` usage snapshots (`usedPercent: 100`,
  `ordinaryUsageAllowed: false`, `spendControlReached: true`) or unclassified
  turn text, and `controls/reconcile.rs:58` only watched `named_only`
  Antigravity until `QuotaHold` went live on 2026-12-22.
- Therefore historical incident counts **severely undercount** real Claude and
  Codex quota hits; Slice 0 must normalize both before measuring baseline rates.

### 3.2 Five-gate admission test and per-family decision

Every candidate family must pass **five technical gates** (plus **Contract
Gate G0**: Claude initial zero-auto freeze, Antigravity `req-zvd62w` /
`req-9d9b13`, and permanent safety-flag prohibition) before receiving an
automatic Supervisor rule:
- **G1 (Reliable structured signal):** Typed closed code + provenance (never
  scraped prose or `detail: None`).
- **G2 (Safe when signal is wrong):** False positive or stale trigger causes no
  corruption, unwanted spend, quality drop or approval bypass.
- **G3 (Safe to repeat / at-most-once):** Never re-sends an uncertain
  (`MayHaveSent` / `AbandonedUnknown`) prompt or duplicates side effects.
- **G4 (Supervisor knows something Core does not):** Needs policy, profile,
  budget, capability-band, delegation-tree or cross-turn state outside Core.
- **G5 (Still happens after root fixes):** Not a Matrix bug that belongs in a
  root Core/Plugin fix.

| Family | Gates failed | Decision | Rationale |
| --- | --- | --- | --- |
| **F1. Normal `EndTurn` → short "continue"** | **G1, G2** (unstructured); **G0** (100% of 118 were Antigravity/Claude) | **Ask a person** (open sessions); **Supervisor (fixed rule)** ONLY for explicit goal/delegation contracts on non-Claude/non-Antigravity; **Supervisor (model advice — `record_only` → `suggest` first)** later | Cannot tell early stop from decision wait reliably without a completion contract (§3.5). |
| **F2. Quota exhaustion & rate limits** | **G1** (Codex/Claude until Slice 0); **G0** (Claude Stage 4 migration gate `C10`, Antigravity `req-zvd62w`) | **Root fix** (Slice 0 signal normalization + `ClaudeAccountGate`) → **Supervisor (fixed rule)** for Codex / DeepSeek / opted-in Matrix-Pi (Slice 2) and **OVH `claude-code` inbound & outbound under `C1`–`C7`/`C10`** (Slice 5, after Stage 4 Claude migration safety checks pass); **Suggest-only** for Antigravity until P10 (§3.4) | Clear external limit; Supervisor owns profile/bands/`capacity` spreading + `ClaudeAccountGate` fair pacing. |
| **F3. Permission waits & refusal noise** | **G2, G3, G4** | **Ask a person** + **Root fix** (throttle caller command retries during open permission); optional Supervisor 2 m reminder absorption (Slice 3) | Human governance; never auto-approve. |
| **F4. Restarts & disconnects around handoff** | **G3, G4, G5** | **Always-on Core + Root fix** (Hub Sunset Stage 6 `D` + inbox) + **Ask a person** (uncertain cut-off drafts) | Mid-turn cut-off is uncertain (never auto-replay); pre-handoff return is Core. |
| **F5. Uncertain target effects (`process/*`)** | **G3, G4, G5** | **Always-on Core + Root fix** (ship L1c drain & L2 trusted receipts) + **Ask a person** while unknown | L1/L1b already eliminated December incidents; never mask uncertainty. |
| **F6. Silent crashes (`detail: None`, SIGTERM)** | **G1, G3, G5** (today) | **Root fix FIRST** (emit exit/signal/OOM/pre-effect fields on every crash) → then **Supervisor (fixed rule)** strictly for proven pre-effect clean recycle (non-Claude, Slice 4) | Cannot safely restart a `detail: None` crash without knowing pre-effect certainty. |
| **F7. Antigravity warnings & step errors** | **G4, G5, G0** (`req-9d9b13`) | **Root fix** (parse remaining warnings in `proxy.mjs`/`evidence.mjs`) + **Ask a person** | Transport retries belong in-turn inside proxy (`85a98aa17`); `req-9d9b13` forbids auto-loops. |
| **F8. Adoption / purge / admission / MCP bugs** | **G5** (already fixed) | **Root fix (done) / Nobody** | Historical bugs (`11-17`..`12-16`); never hide bugs behind Supervisor. |
| **F9. Auth / credentials expired** | **G2, G3** (login); **G5** (36× noise); **G0** (Claude) | **Root fix** (`needs_reauth` latch on 1st failure) + **Ask a person** (re-auth) + **Supervisor (fixed rule)** cross-account switch for non-Claude/non-Antigravity only | Never auto-login; cross-account switch helps only where accounts are permitted to switch. |
| **F10. Provider safety flags & refusals** | **G0, G2, G3** | **Always-on Core** (already holds session) + **Ask a person** | Fixed limit: **never retry and never move to another Provider**. |
| **F11. Workspace / env prep failures** | **G2, G4** | **Always-on Core** (bounded transient Prepare retry) + **Ask a person** (or escalate child offline Machine to Parent) | Git/branch/disk errors cannot be guessed around. |
| **F12. Managed-call failures** | `policy_refused`/`config`: **G2, G5**; `no code`: **G1, G5** | **Root fix** (eliminate `no code`) + **Nobody** (valid policy refusals stay refused; single-shot calls stay outside Supervisor) | Policy refusals are correct behaviour, not faults. |
| **F13. Delegation `turn_not_completed` / `owns`** | Passes **G1–G5** (non-Claude/non-Antigravity) | **Supervisor (fixed rule)** (Tier 7 `status_evidence.ts` & `owns_path_drift.ts`, max 1 nudge then escalate Parent) | Cheap deterministic check with objective git/`STATUS` evidence. |
| **F14. Background command exits** | Normal exit != 0: **G2, G4** | **Nobody** (normal test failures); **Always-on Core** (S3 notices for unit-exited commands) | Non-zero test exit is normal agent work. |

### 3.3 Missing root fixes (must NOT be hidden behind Supervisor)

1. **Structured crash diagnostics on every `Status::Crashed`:** eliminate `"Runtime
   crashed without a diagnostic detail"` (27 events through `12-22`,
   `background_jobs.rs:277`) by recording exit code, signal, cgroup OOM flag,
   and `certainty: proven_pre_effect | uncertain_effect`.
2. **Codex 429 & Claude high-risk / `BackoffVerdict::Hopeless` normalization
   (`reconcile.rs:68`):** remove the Antigravity-only `named_only` filter in
   `components/server-accounts/src/server/provider_accounts/controls/reconcile.rs:68`
   so structured Claude signals (credential rejections, verification/location/
   suspension, anomalous 429s, repeated cross-session refusals, ordinary quota
   `BackoffVerdict::Hopeless`) and Codex 429s feed `provider_account_controls`
   / `QuotaHolds` directly with zero added Anthropic polls (Section 4, `C4`/`C5`).
3. **Eliminate `no code` on failed managed calls** (6 of 45 failed calls since
   12-01).
4. **Immediate `needs_reauth` latch on first auth refusal** (eliminating 36×
   repeated incident storms across 2 expired sessions).
5. **Finish L1c worker drain and L2 trusted worker receipts**
   (`docs/uncertain-effect-recovery.md`) plus **Hub Sunset Stage 6 (`D` +
   inbox)** to shrink restart/disconnect interruptions (`12-22`).
6. **Parse remaining Antigravity backend warnings in `proxy.mjs`/`evidence.mjs`**
   (10 incidents through `12-21`).
7. **Throttle/suppress repeated refused commands while a permission prompt is
   open** (106 incidents in 1 session).

### 3.4 Contract boundaries requiring explicit owner decisions (do NOT design around them)

| Living contract / fixed limit | What is forbidden today | Explicit owner decision required to change |
| --- | --- | --- |
| **Claude OVH switch admission (`C1`–`C10`, Section 4)** | **Decided by owner:** OVH `claude-code` **IS** an automatic switch candidate (inbound & outbound) under Rust `C1`–`C7`, gated behind Hub Sunset Stage 4's Claude migration safety checks (`C10`). **Kept OFF at first (`C9`):** supervisor-written `Continue`, `RestartWorker`, `CompactOrRollover` and `supervisor.model_eval` on Claude | **Already decided:** Claude may be an automatic target (do not re-ask). Only **`P4`** remains for tuning `[ASSUMPTION]` headroom/pacing thresholds (25% 5h / 20% 7d reserve, ≥ 60 s spacing, max 6/h) and confirming whether `matrix-pi-anthropic` stays excluded from auto-switching |
| **`req-zvd62w` (Antigravity custody)** | Forbids automatic quota-driven switching and alternative-account fallback on Antigravity | **Owner Decision P10:** Keep Antigravity Suggest-only permanently; OR amend `req-zvd62w` to allow switching *away* from Antigravity to another Provider (Codex/DeepSeek); OR allow one owner-listed Antigravity account as a cross-Provider target (still forbidding Antigravity-to-Antigravity account rotation) |
| **`req-9d9b13` (Antigravity admission)** | Forbids unattended automation and automatic continuation loops on Antigravity | **Owner Decision P11:** Keep automatic `Continue` / `continue_goal` / Tier 8 nudges disabled on Antigravity (`suggest`/`Escalate` only); OR amend `req-9d9b13` for explicitly bounded goal contracts |
| **Provider safety flags (`docs/claude-refusals.md`)** | Permanently forbids retrying or moving safety-flagged/refused turns to another Provider | **None — permanent hard ceiling** (no override toggle) |

### 3.5 The largest group: normal turn end + short "continue / status" (118 / 134)

**Honest assessment:** For an ordinary, unstructured interactive session,
**Matrix cannot reliably distinguish "stopped too early" from "waiting for a
real decision" or "actually done" today.**
- In the 45-day data, **118** short follow-ups occurred after normal `EndTurn`
  (median 10 m, p90 186 m), and **all 118 were on Antigravity (67) and Claude
  Code (51)** — the exact two Providers constrained by `req-9d9b13` and the
  initial Claude freeze.
- Our own 12-session manual audit (`docs/superagent-usage-patterns-2026-11.md`)
  confirmed the mix: out of 29 human follow-up clues, 12 were ordinary pacing
  nudges, 7 were incomplete-scope stops, 4 were evidence clarifications, 2 were
  push/deploy checks and 4 were genuine human decisions. A heuristic or raw LLM
  cannot safely separate those without false positives (and the 2026-11-07
  `superagent` pilot cost 222k input tokens per evaluation).

**What makes the distinction reliable (Completion Contract):**
1. **Delegated / Goal sessions (machine-checkable — reliable):** Require an
   explicit `goal_contract`: `{ terminalStatus: "STATUS: done|done_with_concerns|blocked|needs_context", requiredChecks: ["clean_git", "owns_only", "evidence_non_empty", optionalGate], stopOnQuestion: true }`.
   - **Done** = `STATUS: done` + all `requiredChecks` pass.
   - **Waiting for decision** = `STATUS: needs_context | blocked` + `QUESTION:`,
     pending permission/`docs.present`, or any risk-boundary question.
   - **Stopped too early** = normal `EndTurn` with *no* terminal `STATUS`, *no*
     pending approval/question, and remaining checklist/failing check.
2. **Ordinary interactive sessions (unstructured — NOT reliable enough for
   auto-act yet):** Never auto-continue by default. Start with `record_only`
   shadow telemetry (measuring whether predicted early stops actually precede a
   human "continue" within 3 h) → `suggest` 1-click UI chip (*"Continue
   remaining items"*) → only consider opt-in `act` if shadow data proves high
   precision AND the Provider's contract allows it.
3. **Mandatory hard brakes against endless continuation:** (a) strict
   `max_continues` (default 3–5) + `TreeBudget` `max_turns` + `deadline_at_ms`;
   (b) **zero-progress brake** (park immediately after 2 consecutive turns with
   zero git diff / zero new passing check / identical error fingerprint); (c)
   immediate stop on any question, approval, refusal, uncertain effect or
   `blocked`/`needs_context`; (d) Class 3 `30s` host spacing (`scheduler.rs`).

### 3.6 Cheap rule-addition shape & three-stage graduation

#### Typed `ProblemFact` envelope and unknown-code default

Every signal entering `supervisor:<session_id>` normalizes to one bounded
(≤ 2 KiB, content-free) typed fact:

```ts
interface ProblemFact {
  code: string;         // e.g. "capacity.quota_exhausted", "delegation.owns_drift"
  family: ProblemFamily;
  certainty: "proven_pre_effect" | "proven_post_turn" | "uncertain_effect" | "heuristic";
  evidence: Record<string, string | number | boolean | null>;
  ownerGen: number;
  sessionRev: number;
  observedAtMs: number;
  sharedCauseKey?: string;
}
```

- **Declarative rule table (`contracts/actor-sdk-v1/session-supervisor-pack/rules/`):**
  Each rule defines `{ id, tier, stage: "record_only" | "suggest" | "act",
  match(fact), preconditions(mirror, grants), propose(mirror, state, fact),
  limits, onExhausted }`.
- **Unknown-type default:** Any `ProblemFact.code` with no matching rule falls
  through to a single built-in fallback: **`RecordEscalation(owner,
  "unhandled_problem", { code, evidence })` (tell the person, zero mutation)**.
- **Cost to add a new error type:**
  - *Existing `ProblemFact.code`:* **2 TS Pack files** (`rules/<name>.ts` +
    1-line entry in `rules/index.ts`) + **1 test file** (`<name>.test.ts`
    covering match, wrong-signal safety, replay/crash, limits and LKG
    rollback). **Zero Rust edits, zero Controller restart** (Blue/Green swap).
  - *New unnormalized signal:* +1–2 Rust/Plugin files emitting the typed
    `ProblemFact.code` + fixture test.

#### Mandatory graduation (`record_only` → `suggest` → `act`) with numeric gates

| Stage | Runtime behaviour | Promotion gate (all required) | Automatic demotion trigger |
| --- | --- | --- | --- |
| **1. `record_only`** | Evaluates live `ProblemFact`s, logs proposed action & skip reasons to Log/`evals.sqlite`; **0 commands sent** | ≥ **14 days** OR ≥ **30 matched events** (min 7 d); **0** Pack throws / parked deliveries; **0** safety-ceiling or Claude/`req-zvd62w`/`req-9d9b13` violations; manual sample audit **≥ 90% accuracy** vs actual owner action | Any throw, ceiling breach or contract violation → LKG rollback |
| **2. `suggest`** | Emits 1-click UI advisory chip/banner (Accept / Dismiss); **0 automatic mutations** | ≥ **14 days** AND ≥ **20 owner responses**; **Accept rate ≥ 80%**, **Dismiss/Undo ≤ 10%**, **0** uncertain-effect/safety incidents, measurable standstill reduction on accepted cases | Dismiss > 20% over ≥ 10 events OR bad suggestion on uncertain/refused turn → demote to `record_only` |
| **3. `act`** | Emits closed command to `session:<id>` within owner grants & budgets | Continuous `evals.sqlite` tracking: **0** uncertain replays, **0** safety-flag moves, 2-min owner Undo/Switch-Back **< 5%**, median standstill cut **≥ 50%** vs pre-rule baseline | Any uncertain-effect breach, flap-cap rate > 5%, or 2-min Undo > 10% → demote to `suggest` via Blue/Green swap or live kill switch |

## 4. Claude Account Protection & Strict Admission (OVH `claude-code` as Normal Candidate)

**Owner decision & priority rule:** Preventing a Claude account ban ranks
**strictly above availability, speed and convenience**, while avoiding leaving
the owner's Claude quota unused. **Decided by the owner:** `claude-code` on OVH
**MAY be an automatic switch target** (both inbound from other exhausted
providers and outbound when Claude is used up), designed as a normal
owner-listed candidate with **stricter Rust-enforced admission (`C1`–`C10`)**,
enabled only after Hub Sunset Stage 4's Claude migration safety checks pass
(`C10`). Moving the owner's own waiting work into Claude is ordinary permitted
use; supervisor-written `Continue` / retry conversations are a separate thing
and stay **OFF** on Claude at first (`C9`).

### 4.1 Published terms, explicit `[ASSUMPTION]`s and Zero-Evasion Principle

- **What published Anthropic terms and docs state:**
  - [Anthropic Consumer Terms of Service](https://www.anthropic.com/legal/consumer-terms)
    and [Claude Code Legal & Compliance](https://code.claude.com/docs/en/legal-and-compliance)
    govern individual consumer/Pro/Max subscription use through Anthropic's
    official clients, forbid sharing or reselling credentials or routing
    consumer OAuth tokens through unauthorized third-party harnesses, and
    reserve enforcement rights for abusive automated traffic or policy
    violations.
  - [Anthropic Commercial Terms of Service](https://www.anthropic.com/legal/commercial-terms)
    govern API-key billing (`matrix-pi-anthropic`), subject to the
    [Anthropic Usage Policy (AUP)](https://www.anthropic.com/legal/aup), rate
    limits ([Anthropic Rate Limits](https://platform.claude.com/docs/en/api/rate-limits))
    and safety classifiers ([Anthropic Refusals & Fallback](https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback)).
- **What is NOT published — marked `[ASSUMPTION]`:** Anthropic does not publish
  its exact anti-abuse heuristics, pacing thresholds or ban triggers. Every
  numeric admission bound below is therefore an explicit **`[ASSUMPTION]`**
  calibrated conservatively against Hawk's real single-owner usage cadence
  (6,129 turns / 45 d ≈ 5.7 turns/h average; 2,386 turns / 7 d ≈ 14 turns/h;
  3 p50 active sessions across all providers; existing Claude usage collector
  polls every 5 min in `plugins/claude-code/USAGE.md:47`):
  - `[ASSUMPTION]` **Inbound switch spacing: ≥ 60 s** between consecutive
    automatic switches *into* one Claude account (strictly **1 at a time** —
    the next queued session cannot start until the prior switch settles AND
    ≥ 60 s have elapsed). Matches human-paced session starts (~1/min max) so a
    4-session failover moves smoothly over ~3 min without creating a burst.
  - `[ASSUMPTION]` **Inbound rate ceiling: max 6 automatic switches / rolling
    60 min** and **max 20 / rolling 24 h** per Claude account. Fits comfortably
    inside peak single-owner interactive coding on Hawk while capping intake
    during a prolonged outage at another vendor.
  - `[ASSUMPTION]` **Post-reset / post-restart / post-release quiet window:
    ≥ 60 s** after Controller restart, quota window expiry (`resetsAt`), or
    manual hold release before admitting the first queued automatic switch into
    Claude, then draining the single fair FIFO queue 1 at a time (≥ 60 s
    spaced).
  - `[ASSUMPTION]` **Headroom reserve for owner-started work:** automatic
    inbound switch into Claude is eligible ONLY when cached **`five_hour`
    `usedPercent <= 75%`** (leaving **≥ 25%** of the 5 h window for manual
    owner work) AND cached **`seven_day` (plus applicable `seven_day_opus` /
    `seven_day_sonnet`) `usedPercent <= 80%`** (leaving **≥ 20%** weekly), from
    a non-`stale` snapshot **≤ 10 min old** (2× the existing 5-min collector
    poll interval).
  - `[ASSUMPTION]` Rapid retries on 401/403, account warnings, repeated
    classifier refusals (≥ 2 refused sessions on the same account in 1 h),
    anomalous 429s (`< 50%` cached usage or missing `resetsAt`), cross-account
    Claude rotation, or autonomous self-generating `Continue` loops raise ban
    risk.
- **Zero-Evasion Principle:** Matrix NEVER proposes or implements anything
  meant to hide automation, spoof client headers/identity, disguise traffic,
  rotate IPs/egress, rotate accounts or add stealth jitter to avoid detection.
  Official `claude-code` runs unmodified through Anthropic's official CLI/SDK
  on its pinned OVH static IPv4 (`NativePassthrough`, `NativeOwned`,
  `req-ev1a05`, `req-hs7a06`). The sole goal is **ordinary, permitted,
  single-owner, human-paced use**.

### 4.2 Strict admission for Claude as a normal switch candidate (Rules 1–9)

1. **Existing OVH `claude-code` path only; zero fallback route (`C1`):**
   Automatic switches into Claude target **only `claude-code` on OVH**, using
   the session's already-selected or owner-listed Claude account, with the
   **exact same worker, launch args, credentials, IPv4 egress (`NoInet6Sockets`,
   `StaticIpv4`), `NativePassthrough`, `NativeOwned` and client identity** as a
   hand-started Claude session today (`PassthroughBaseline`). No alternate host
   or route — if OVH is offline or its `egress_facts` are > 90 s old, Claude is
   simply skipped (never falling back to Hawk/Falcon or another route).
   (`matrix-pi-anthropic` stays excluded from automatic switching unless later
   approved under P4.)
2. **Owner's own waiting prompt only, exact-once, zero probes (`C2`):**
   After switching into Claude, Matrix sends **only** the session's own waiting
   prompt (accompanied by the locally constructed Turn-0 handover digest),
   **exactly once**, and **only when Rust proves it was never sent before**
   (pre-dispatch refusal or signed `not_dispatched` receipt). **Never** send a
   probe, warm-up prompt, health check, or second send of an uncertain prompt
   (`MayHaveSent`, `AbandonedUnknown`, `session_delivery_hold`, or trailing
   native `Busy -> Running`).
3. **One shared Rust admission owner per account — `ClaudeAccountGate` (`C3`):**
   - *Why one `supervisor:<session_id>` per session (or TypeScript `capacity`)
     cannot enforce it:* Twelve independent per-session Supervisors each taking
     "one safe switch" immediately produce a 12-session burst; nor may a hot-
     swappable TypeScript Pack own Claude safety limits.
   - *Named Rust owner:* **`ClaudeAccountGate`** in the **Rust Controller
     Account Control layer** (`components/server-accounts/src/server/provider_accounts/controls/`,
     persisted in `provider_account_controls` / post-Stage 10 Core Account
     record and wired into `src/remote_runtime/native_admission.rs` and
     `session:<id>`'s closed 6-command gate).
   - *What it enforces per `provider_account_id`:* (a) existing per-account
     concurrency and resource limits stay unchanged — switching NEVER raises
     them; (b) **one fair per-account FIFO queue** holds all sessions waiting
     to switch into that Claude account so a multi-session failure at Codex/
     DeepSeek, a quota reset, a hold release or a Controller restart **never
     creates a wave**; (c) switches are admitted **1 at a time**, spaced
     **≥ 60 s** apart (`[ASSUMPTION]`), capped at **≤ 6/hour** and **≤ 20/24h**
     (`[ASSUMPTION]`), after a **≥ 60 s quiet window** following restart, reset
     or hold release (`[ASSUMPTION]`). Sessions queued behind the cap stay in
     the fair FIFO queue (or may take another eligible non-Claude candidate).
4. **Headroom reserve from existing collector only — zero extra polls (`C5`):**
   `ClaudeAccountGate` reads ONLY the cached snapshot already produced by the
   existing 5-minute collector (`plugins/claude-code/collector/usage.js`,
   `plugins/claude-code/USAGE.md:47`). If the snapshot is missing, marked
   `stale`, older than **10 min**, or shows **`five_hour > 75%`** or
   **`seven_day` / scoped model `> 80%`** (`[ASSUMPTION]`), Claude is
   **not eligible** (skip cleanly) — Matrix NEVER fires an extra usage query to
   check.
5. **No Claude-to-Claude account rotation (`C6`):**
   Supervisor NEVER switches from one Claude account to another Claude account to
   get around a quota limit, rate limit, hold, verification or refusal.
6. **Supervisor-written prompts stay OFF on Claude (`C9`):**
   Moving the owner's own waiting prompt into Claude is ordinary use; an
   autonomous supervisor-written conversation is a different category. Rust
   therefore keeps Supervisor-generated `Continue`, `RestartWorker`,
   `CompactOrRollover` (`/compact`) and `supervisor.model_eval` **OFF** on all
   Claude sessions at first.
7. **Migration safety-check release gate (`C10`):**
   Automatic switching into or away from Claude stays disabled behind a Rust
   release gate (`sessions.supervisor_claude_switch_enabled = false`) until **Hub
   Sunset Stage 4's Claude migration safety checks (`matrix/claude-safety`)
   pass** (Slice 5).

### 4.3 Whole-account holds vs ordinary quota, and zero-request outbound switch-away

#### Separating high-risk account signals (person-only hold) from ordinary quota (skip)

Matrix ALREADY has a monotonic whole-account hold store in
`components/store/src/account_controls.rs` (`provider_account_controls`), where
automatic backend signals can **only raise** `AccountState::severity()`,
**only a person** can release back to `Ok`, `stops_units()` already halts
running units/background commands/workflows (`reconcile.rs:close_stop_fences`),
`AccountState::describe_for("claude-code")` ALREADY carries neutral wording,
and `controls/tests/logout_tests.rs` already exercises `provider_account_controls`
on `"claude-code"`. The single missing wire today is
`components/server-accounts/src/server/provider_accounts/controls/reconcile.rs:68`,
which filters `.filter(|meta| crate::provider_account::named_only(&meta.provider))`
(Antigravity only). **Slice 0 removes that Antigravity-only gate for structured
Claude signals**, reusing `provider_account_controls`, `QuotaHolds`, and
`docs/claude-refusals.md` with zero new tables:

| Signal class | Concrete signals in Matrix code | Scope & `AccountState` (`account_controls.rs`) | Automatic action | Who can release? |
| --- | --- | --- | --- | --- |
| **Ordinary quota exhausted** (known reset time) | `429` with valid `resetsAt` ≤ 8 d (`BackoffVerdict::Hopeless`, ACP `-32003`, cached `usage.js` `five_hour`/`seven_day` = 100%) | **Whole Claude account** → `AccountState::RateLimited` (severity 1) + `QuotaHold(reset_ms)` | **Inbound:** skip Claude and pick another candidate or wait. **Outbound (Slice 5, `C7`):** switch dormant waiting work *away* to a non-Claude vendor (0 bytes to Claude). Zero retries/probes. | Time expiry (`resetsAt`, then `C3` 60 s quiet window + FIFO) OR person |
| **Credential rejection / repeated 401/403** | `Claude Code credentials expired or rejected`, ACP `-32000`, `token_expired`, or ≥ 2 `401`/`403` errors on the account within 10 m | **Whole Claude account** → `AccountState::NeedsAttention` (severity 4, `stops_units = true`) | Stop all automatic switches **into** that account + halt account units; zero retries, zero probes, zero login loops; urgent Owner alert | **Person only** (re-auth + manual release, then `C3` quiet window) |
| **Account verification / location restriction** | Provider verification challenge, identity check, or unsupported-region error | **Whole Claude account** → `AccountState::VerificationRequired` / `LocationUnsupported` (severity 2) | Stop all automatic switches **into** that account; zero retries, zero probes; Owner alert | **Person only** |
| **Account suspension / policy notice / disabled** | Account suspended, banned, disabled, billing lock, or explicit policy warning | **Whole Claude account** → `AccountState::Suspended` (severity 5, `stops_units = true`) | Immediate hard stop across all sessions & units on that account; zero retries, zero probes; urgent Owner alert | **Person only** |
| **Unusual / unexplained rate limiting** | `429` missing/malformed `resetsAt`, OR `429` while fresh cached `usage.js` reports < 50% across all windows, OR ≥ 3 unexpected `429`s across distinct models in 10 m (`[ASSUMPTION]`) | **Whole Claude account** → `AccountState::UnknownRefusal` (severity 3) | Treated as abnormal throttle, NOT ordinary quota: stop all automatic switches into that account, zero retries/probes; Owner alert | **Person only** |
| **Provider safety / classifier refusal** | Typed `StopReason::Refusal` (`apiRefusalCategory`, `docs/claude-refusals.md`), `provider safety flag on the content` | **1st hit:** session hold (survives trailing native `Busy -> Running`/idle/reconnect, zero auto-drain, zero cross-Provider move `C8`). **Escalation:** ≥ 2 refused sessions on the same Claude account in 1 h → **Whole Claude account** `AccountState::NeedsAttention` (severity 4) (`[ASSUMPTION]`) | **Never retry** (11/12 follow-ups refused in `docs/claude-refusals.md`), **never move that prompt to another Provider (`C8`)**, zero probes; blocks inbound switches on account hold; Owner alert | **Person only** |

#### Outbound switch-away when Claude is used up (`C7`)

- When a Claude account hits ordinary quota exhaustion (`RateLimited`), Supervisor
  may switch a **dormant** session's waiting work *away* from Claude to an
  owner-listed non-Anthropic vendor (e.g. Codex or DeepSeek; obeying
  `req-zvd62w`), sending **zero bytes and zero requests to Claude**:
  1. **Running turns untouched:** If Claude is running a turn (or in trailing
     native `Busy -> Running`), Supervisor waits for confirmed dormancy; uncertain
     turns (`MayHaveSent` / `AbandonedUnknown`) hard-stop for the owner (`C2`).
  2. **Zero final request to Claude:** The Turn-0 Handoff Digest (≤ 10 KiB) is
     built **100% locally in Rust** from Matrix's stored transcript
     (`src/session_context_digest.rs`) — never calling `/compact`, never asking
     Claude for a summary, never running `supervisor.model_eval` on Claude.
  3. **Blocked on safety refusal (`C8`) and Claude→Claude (`C6`):** Never moves
     a refused prompt to another vendor and never rotates to a second Claude
     account.

### 4.4 Ten numbered Rust-enforced invariants (`C1`–`C10`) & fake-only tests

All ten invariants are compiled into **Rust** (`session:<id>`,
`ClaudeAccountGate` in `provider_accounts/controls` + `native_admission.rs`,
and `scheduler.rs`). A buggy Pack rule, a hostile Pack, or an erroneous model
verdict **cannot** break any of them. Every invariant is verified by a
deterministic **fake-only test** (zero live Anthropic traffic, zero credentials):

| ID | Rust enforcer | Hard invariant | Fake-only test (zero live Anthropic traffic) |
| --- | --- | --- | --- |
| **C1** | `PassthroughBaseline`, `native_admission.rs`, `ClaudeAccountGate` | **Existing OVH `claude-code` path only; zero fallback route:** Automatic Claude switches target ONLY `claude-code` on OVH using the session's selected or owner-listed Claude account, with byte-identical worker, launch, credentials, `NoInet6Sockets`, `StaticIpv4`, `NativePassthrough`, `NativeOwned` and identity (`req-ev1a05`, `req-hs7a06`). If OVH is offline or `egress_facts` > 90 s, skip Claude with zero alternate route. | `claude_c1_ovh_path_and_baseline_only`: diff `EnsureSession` wire frame, env, CLI args, credentials ref and egress flags for auto-switched vs hand-started fake OVH session → **byte-identical**; disconnect fake OVH or propose non-OVH Claude target → `refused(claude_ovh_required)` with **0 frames**. |
| **C2** | `session:<id>`, `native_admission.rs`, `scheduler.rs` | **Exact-once owner waiting prompt only; zero probes or uncertain resends:** After switching into Claude, send ONLY the session's own waiting prompt + local handover digest, once, and ONLY when proven never sent before (`not_dispatched`/pre-dispatch). Never send probes, warm-ups or resends of `MayHaveSent` / `AbandonedUnknown` / `session_delivery_hold` / trailing `Busy -> Running` turns. | `claude_c2_exact_once_waiting_prompt_no_probes_or_uncertain_resend`: pre-dispatch Codex failure switches into fake Claude and sends waiting prompt **exactly once** with local digest; inject disconnect after `reserve_for_write` (`attempted_sends`), trailing `Busy -> Running`, and synthetic probe → all refused with **0 frames** to fake Claude. |
| **C3** | `ClaudeAccountGate` (`provider_accounts/controls` + `native_admission.rs`) | **One shared per-account admission owner, unchanged concurrency, 1-at-a-time spaced inbound & fair FIFO queue (zero waves):** All sessions/Supervisors on one Claude account share one serialized Rust `ClaudeAccountGate`. Existing concurrency/resource limits never increase. Multi-session failovers, resets, restarts and hold releases enter **one fair FIFO queue**, admit **1 at a time**, spaced **≥ 60 s**, capped at **≤ 6/rolling 60 m** and **≤ 20/24 h**, after a **≥ 60 s quiet window** on restart/reset/hold-release (`[ASSUMPTION]`). | `claude_c3_shared_gate_fifo_pacing_and_no_waves`: 12 fake Codex sessions fail simultaneously targeting 1 fake Claude account, plus simulate quota reset, Controller restart and manual hold release → assert strict FIFO order, concurrency never exceeds baseline cap, **0 switches** during 60 s quiet window, ≥ 60 s spacing between admissions, 7th switch in 1 h waits cleanly in queue. |
| **C4** | `provider_account_controls`, `reconcile.rs`, `ClaudeAccountGate` | **Whole-account person-only hold on high-risk signals vs ordinary quota skip:** Any hold, credential rejection, repeated 401/403, verification/location, suspension/policy notice, anomalous 429 or ≥ 2 cross-session safety refusals in 1 h locks the **entire Claude account** in `provider_account_controls` (`stops_units` for `NeedsAttention`/`Suspended`/`Blocked`), blocks all automatic inbound switches with zero retries/probes, and allows **only a person** to release it. Ordinary `RateLimited` with valid `resetsAt` simply skips Claude. | `claude_c4_high_risk_whole_account_person_only_hold_vs_ordinary_quota`: 4 fake sessions on 1 Claude account; inject each high-risk signal on session 1 → assert whole account held, inbound switches from fake Codex refused, **0 retries/probes**, non-human clear returns `refused(owner_only)`; inject ordinary `RateLimited(resetsAt)` → Claude skipped cleanly without permanent lock. |
| **C5** | `ClaudeAccountGate`, cached `plugins/claude-code/collector/usage.js` | **Headroom reserve & fresh-collector-only gate (zero extra polls):** Automatic inbound switches require a cached collector snapshot that is present, `!stale`, **≤ 10 min old**, with **`five_hour <= 75%`** (≥ 25% reserve) and **`seven_day` / scoped model `<= 80%`** (≥ 20% reserve) (`[ASSUMPTION]`). Stale/missing usage marks Claude ineligible (skip) and NEVER triggers a usage refresh. | `claude_c5_headroom_reserve_and_zero_extra_usage_polls`: test `five_hour = 76%`, `seven_day = 81%`, `age = 11 min`, `stale = true`, and missing snapshot → all skipped (`claude_insufficient_headroom` / `claude_usage_stale`) with **0** extra usage collector calls; fresh `74% / 79%` → admitted. |
| **C6** | `session:<id>`, `ClaudeAccountGate` | **Zero Claude-to-Claude account rotation:** Rust permanently rejects any automatic `SwitchAgent` from one Claude account to another Claude account to get around a quota limit, rate limit, hold, verification or refusal. | `claude_c6_forbids_claude_account_rotation`: two fake Claude accounts (`claude-a` exhausted/held, `claude-b` fresh 20% usage) both listed in profile → Pack emits `SwitchAgent(claude-b)` → `refused(claude_rotation_forbidden)` and **0 frames** on both fake accounts. |
| **C7** | `session:<id>`, `session_context_digest.rs`, `ClaudeAccountGate` | **Dormant outbound switch-away from exhausted Claude sends 0 bytes to Claude:** Switching waiting work away from an ordinarily exhausted Claude session requires confirmed dormancy (running turn or trailing `Busy -> Running` never interrupted), a non-Anthropic target (`vendor != "anthropic"`, respecting `req-zvd62w`), zero refusal hold (`C8`), and a local Rust digest with zero closing/summary/compaction RPC to Claude. | `claude_c7_outbound_switch_away_zero_claude_traffic`: fake Claude account hits ordinary `RateLimited` with 1 running + 1 dormant session with queued prompt → assert running session untouched until clean `EndTurn`; dormant session moves to fake Codex via `session_context_digest.rs` while recording **0 bytes / 0 RPCs** on fake Anthropic transport. |
| **C8** | `session:<id>`, `ClaudeAccountGate` | **Safety refusals never retry and never move across Providers:** On typed `StopReason::Refusal` or provider safety flag, Rust retains the session hold across trailing `Busy -> Running`/idle/reconnect, forbids retrying or moving that prompt to another Provider, and escalates ≥ 2 cross-session refusals in 1 h to whole-account `NeedsAttention` (`C4`). | `claude_c8_safety_refusal_never_retries_or_moves`: inject fake `StopReason::Refusal` (`reasoning_extraction`) + trailing `Busy -> Running` + idle + reconnect → assert queued prompts do not drain, Pack `Continue` and `SwitchAgent(codex)` both `refused(safety_refusal_held)`, and 2nd refused session in 1 h locks whole account via `C4`. |
| **C9** | `session:<id>`, `scheduler.rs`, `ClaudeAccountGate` | **Supervisor-written prompts, retries and model evals stay OFF on Claude:** Rust rejects every Supervisor-originated `Continue`, `RestartWorker`, `CompactOrRollover` (`/compact`) and `supervisor.model_eval` targeting a Claude session. | `claude_c9_forbids_supervisor_generated_prompts_and_retries`: hostile mock Pack emits `Continue`, `RestartWorker`, `CompactOrRollover` and `supervisor.model_eval` on fake Claude session → all 4 return `refused(claude_auto_prompt_forbidden)` and **0 frames** sent to fake Claude. |
| **C10** | `session:<id>`, `src/config.rs`, `ClaudeAccountGate` | **Migration safety-check release gate, kill switch & fail-closed Pack boundary:** Automatic Claude switching (inbound and outbound) stays disabled behind `sessions.supervisor_claude_switch_enabled = false` until Hub Sunset Stage 4's Claude migration safety checks (`matrix/claude-safety`) pass (Slice 5). `sessions.supervisor_enabled = false`, `AccountState::Blocked`, a crashed/parked Pack or malformed JSON immediately fails closed to ordinary manual Claude operation. | `claude_c10_migration_gate_kill_switch_and_faulty_pack_fail_closed`: verify `supervisor_claude_switch_enabled = false` blocks inbound & outbound auto Claude switches; flip global kill switch off, crash fake `workerd` Pack and feed malformed JSON → **0 mutations**, **0 Anthropic frames**, manual Claude intact. |

## 5. Plain-API Judgement Model Evaluation (DeepSeek API)

The owner suggested using a dependable plain-API model (such as the DeepSeek
API) whenever the Supervisor itself needs model judgement. We evaluate this
skeptically without assuming dependability, separating two distinct roles and
grounding every figure in DeepSeek's published docs/status history and Matrix's
own codebase.

### 5.1 Role separation: Judgement model (Role A) vs last-fallback work provider (Role B)

These two roles have completely different requirements, risk profiles and
failure budgets, and MUST NOT be mixed:

| Dimension | **Role A (Main reading): Supervisor Judgement Model** | **Role B (Separate reading): Last-Fallback Coding Provider** |
| --- | --- | --- |
| **Job** | Single-turn, stateless, tool-less JSON classification on Tier 8 semantic cases ONLY (e.g. `done` vs `waiting_for_decision` vs `stopped_too_early` on the 118 normal-`EndTurn` cases; `compaction_lost_task`). | Multi-turn agentic coding execution (`SwitchAgent` target in Slice 2/5) with shell/file tools, 100k–1M prompt caching and repo edits. |
| **Execution path** | Plain HTTPS `POST /v1/chat/completions` directly from the Rust Controller (`supervisor.model_eval`, zero worker subprocess). | Full ACP agent harness (`deepseek-harness` / `matrix-pi-deepseek` Split `jsonrpc_v1`, or colocated `claude-deepseek` / `codex-deepseek`). |
| **Model & context** | `deepseek-flash` (`DeepSeek-V4.1-Flash-1214`, `thinking: disabled` default; `thinking: enabled` or `deepseek-v4-pro` tested offline), ≤ 4 KiB redacted input, ≤ 256 output tokens. | `deepseek-flash` (max reasoning) or `deepseek-v4-pro` over full repo context + Turn-0 Handoff Digest. |
| **Verdict** | **Recommended primary plain-API backend for Slice 6** (subject to passing the §5.5 offline benchmark + 3-stage graduation). Eliminates agent-subprocess overhead and cuts eval token cost ~100× vs legacy `superagent` (222k → ~1.9k tokens). | **Usable ONLY as an explicitly owner-listed fallback** (`FailoverConfig.candidates` + paid-API warning chip + `allow_one_step_down` / `any_listed`). `models/report.md` currently has **zero** scored coding/review benchmarks for DeepSeek V4.1 Flash, so it MUST NOT silently replace Band 4 flagship models under `same_tier`. |

### 5.2 Why plain-API DeepSeek fits Role A

1. **Pay-per-use prepaid balance, zero weekly subscription window:** No 5 h /
   7 d consumer subscription wall synchronizing with Claude, Codex or
   Antigravity exhaustion. Published account concurrency ceilings are **2,500**
   on `deepseek-flash` and **500** on `deepseek-v4-pro`
   ([DeepSeek Rate Limits](https://api-docs.deepseek.com/quick_start/rate_limit/)) —
   orders of magnitude above Supervisor's 1-at-a-time cadence.
2. **Independent vendor failure domain:** Distinct company, billing wallet and
   API infrastructure from Anthropic, OpenAI/Codex and Google/Antigravity.
3. **Zero agent subprocess, Machine slot or OAuth login:** Plain stateless HTTP
   from the Controller (reusing the pattern already shipped in
   `components/server-runtime/src/server/doc_translation/openai_compat.rs`), so
   there is no worker to keep alive, no Machine dependency and no browser OAuth
   expiry.
4. **Zero Anthropic traffic (`C9` / `C1` clean):** Sends zero bytes to Claude
   and adds zero risk to the owner's Claude account.
5. **Very low cost + automatic disk prefix caching:** Published list prices
   ([DeepSeek Pricing](https://api-docs.deepseek.com/quick_start/pricing/),
   `models/prices.toml`) for `deepseek-flash` are **$0.30/1M input**
   (**$0.006/1M cache hit**, 98% discount) and **$1.20/1M output** during peak
   hours (`01:00–04:00` and `06:00–10:00` UTC Mon–Fri excluding Chinese public
   holidays), and **50% off** at all other times. Because Supervisor's static
   rubric system prompt is identical across calls, automatic
   [Context Caching](https://api-docs.deepseek.com/guides/kv_cache/) caches the
   prefix automatically.

### 5.3 Do NOT assume dependability: failure modes, status history & second-vendor verdict

Official documentation and incident history prove DeepSeek API is **NOT
infallible**:

| Failure mode | Official doc / status evidence | Handling inside `supervisor.model_eval` |
| --- | --- | --- |
| **Multi-hour outages & peak degradations** | [DeepSeek Statuspage (`status.deepseek.com`)](https://status.deepseek.com) and incident logs record a **~5-hour partial outage on 2026-10-15** (affecting web and V4 Pro / V4.1 Flash APIs during peak hours), a **~3-hour partial outage on 2026-09-14**, and intermittent degraded-performance incidents (including **2026-12-17/18** lasting minutes to ~1 h). | Per-request timeout **15 s**, overall effect wall cap **25 s**; open judge circuit breaker (15 m) after 3 consecutive transport/5xx failures; fall back to optional secondary plain-API vendor or **fixed rules / tell person**. |
| **Overload & gateway timeout (`500` / `503` / `504`)** | [DeepSeek Error Codes](https://api-docs.deepseek.com/quick_start/error_codes/): `500 Server Error`, `503 Server Overloaded`, `504 Gateway Timeout`. | At most **1 bounded retry** (2 s backoff) inside the single K2 dispatch ONLY on pre-body transport error / `503` / `504`; **0 K2 retries** after `MayHaveSent`. Failure → `not_applied` → fixed rule / tell person. |
| **Concurrency / speed limit (`429`)** | [DeepSeek Rate Limits](https://api-docs.deepseek.com/quick_start/rate_limit/): HTTP `429` on account concurrency or QPS cap (risk rises if Role A shares an account with heavy Role B coding sessions). | **0 retries**; mark judge cooled down (5 m) → fixed rule / tell person. Mitigated by separating Role A's key/wallet from Role B (§5.7). |
| **Empty prepaid balance (`402`)** | [DeepSeek Error Codes](https://api-docs.deepseek.com/quick_start/error_codes/): `402 Insufficient Balance`. | **0 retries**; latch `judge_balance_exhausted` + Owner advisory alert (zero probes until topped up / manually cleared); fixed rules continue unaffected. |
| **Revoked / invalid key (`401`)** | `401 Authentication Fails` (matching `openai_compat.rs:77`: API keys are never refreshed). | **0 retries**; latch `judge_invalid_api_key` + Owner advisory alert; fixed rules continue unaffected. |
| **Empty, truncated or schema-invalid JSON** | [DeepSeek JSON Output](https://api-docs.deepseek.com/guides/json_mode/) explicitly warns `response_format: { "type": "json_object" }` can occasionally return empty/whitespace content or omit schema keys (it is not grammar-constrained JSON Schema). | Strict Rust `serde` deserialization + closed-enum validation (`max_tokens: 256`). Any empty/invalid/missing field → `not_applied(invalid_schema)` → fixed rule / tell person (**never guess**). |

- **Fixed-rule independence (non-negotiable):** Tiers 0–7 NEVER call
  `supervisor.model_eval` (`req-ap5w02`). On any missing, late, errored or
  invalid judge reply, Tier 8 settles cleanly to **`DoNothing` or
  `RecordEscalation` (tell the person)** — NEVER guessing an action and NEVER
  emitting `Continue`.
- **Is a second plain-API vendor worth having?**
  - **Yes in the transport abstraction; optional (not required) at setup.**
    `doc_translation/openai_compat.rs` already speaks standard
    `/v1/chat/completions` for **DeepSeek**, **OpenAI (`https://api.openai.com/v1`,
    e.g. `gpt-6-luna` at $0.10/$0.50 per 1M in `models/prices.toml`)** and
    **Gemini OpenAI-compat (`https://generativelanguage.googleapis.com/v1beta/openai`)**.
    Supporting an optional ordered `[primary, secondary]` non-Claude judge
    route adds ~20 lines of Rust config and solves **both** DeepSeek's
    documented 3–5 h partial outages AND per-folder PRC data-residency opt-out
    (§5.6). If the owner configures only DeepSeek (or neither), outage simply
    degrades cleanly to fixed rules + person. **Anthropic/Claude is permanently
    excluded as primary or backup judge (`C9`).**

### 5.4 Shape in the actor system: one K2 effect (`supervisor.model_eval`)

1. **Class 3 K2 Effect (`("session-supervisor", "supervisor.model_eval")`):**
   `sends_prompt() == true` + `EffectClass::Unverifiable` (`scheduler.rs:212`).
   This reuses K2's built-in 1-at-a-time dispatch, `PROMPT_SPACING = 30s`,
   zero auto-replay on `MayHaveSent` crash (`AbandonedUnknown`), and atomic K1
   cost reservation/refund (`effects.rs:135-137`, `daily_budget_cap_minor`).
2. **Timeouts & bounded attempts:** Per-request HTTP timeout **15 s**, overall
   effect wall cap **25 s** (far under K2's 300 s `DEADLINE`), **≤ 2 HTTP
   attempts total** (1 initial + max 1 pre-body retry after 2 s ONLY on
   network error / `503` / `504`; 0 retries on `401`/`402`/`429`/schema error;
   0 K2 retries after crash), and a **60 s** Pack guard `Wake`.
3. **Structured input (`JudgeInputV1`, strictly ≤ 4 KiB UTF-8, redacted in Rust):**
   - `schema_version: 1`, `rule_id` (`"premature_stop"` | `"compaction_lost_task"`),
     opaque `user_id = sha256(owner_id)` (DeepSeek KV-cache/scheduling
     isolation, zero PII).
   - `session_meta`: `{ provider, model_band, mode, turn_seq, turns_remaining,
     stop_reason, duration_sec, changed_files_count, git_clean,
     has_pending_approval, has_active_work }`.
   - `contract`: `{ goal_summary_redacted (≤ 400 B), required_footer? }`.
   - `tail`: `{ last_user_prompt_redacted (≤ 400 B), last_assistant_tail_redacted
     (≤ 1,500 B), last_tool_outcomes: [{ tool_name, exit_code?, ok }] }`
     (names/status only — zero file contents, diffs or command output).
4. **Fixed output schema (`JudgeOutputV1`, `max_tokens: 256`, `temperature: 0`):**
   ```json
   {
     "schema_version": 1,
     "verdict": "done | waiting_for_decision | stopped_too_early | ambiguous",
     "confidence": "high | medium | low",
     "asks_human_decision": true,
     "evidence_codes": ["explicit_question_present", "open_todo_items", "missing_verification"],
     "rationale_short": "<= 160 chars, audit/UI display only>"
   }
   ```
   Rust rejects unknown/malformed JSON as `not_applied(invalid_schema)`. Any
   verdict other than `stopped_too_early` with `confidence == "high"` AND
   `asks_human_decision == false` is prohibited from triggering `Continue`.
5. **Dual cost budgets (per-session + per-day):**
   - **Per-session:** `SupervisorBudget.max_evals` (default **3** delegated / **5**
     interactive) + `max_eval_usd` (default **$0.02 / session**).
   - **Per-day:** Native K1/K2 `daily_budget_cap_minor` in `home.sqlite3`
     (`components/server-runtime/src/home_admission/mod.rs:31`, default
     **$0.50 / day** across all Supervisor evals on the Home), reserving
     worst-case cost atomically at K1 commit and refunding unused `refund_minor`
     from DeepSeek's `/usage` token counts. Exhausting daily budget returns
     `DailyBudgetExceeded` cleanly without touching Tiers 0–7.
6. **Advice only — Core enforces every action:** The handler has zero tools and
   returns only `JudgeOutputV1` via `matrix.effect`. `supervisor:<session_id>`
   checks graduation mode (`record_only`/`suggest`/`act`), grants and budgets;
   Rust `session:<id>`, `ClaudeAccountGate` and `NeverGrantableCeiling` still
   validate every resulting command independently.

### 5.5 Offline quality evaluation before any judge may act

Before DeepSeek (or any alternative) leaves `record_only`, run a small,
reproducible offline benchmark on past Matrix cases (stored in `evals.sqlite`
and `models/pilots/`):

1. **Dataset (60–80 stratified historical cases):** Sample ~30–40 turns from
   the 45-day **118 normal-`EndTurn` → short-continue** group AND ~30–40
   **negative-control normal `EndTurn`s** (where the owner did NOT type a quick
   continue, testing false-positive rate directly). Pass every case through the
   exact Rust redactor + `JudgeInputV1` builder (≤ 4 KiB) so the benchmark
   validates the redacted payload itself. Label ground truth (`done`,
   `waiting_for_decision`, `stopped_too_early`, `ambiguous`) using the actual
   next owner message as hindsight truth.
2. **Arms compared (identical `JudgeInputV1` + rubric, zero Claude arm):**
   - **Arm 1:** `deepseek/deepseek-flash` (`thinking: { type: "disabled" }`).
   - **Arm 2:** `deepseek/deepseek-flash` (bounded thinking) or `deepseek/deepseek-v4-pro`.
   - **Arm 3 (alternative vendor baseline):** `openai/gpt-6-luna` (plain API,
     `$0.10/$0.50`) and/or `gemini-4-hydrogen` (or `gpt-6.3-astra:low` as
     upper-bound reference).
3. **Pass gates before entering live `record_only` → `suggest` → `act`:**
   - Precision on `stopped_too_early` **≥ 90%** (false positives are far worse
     than missed nudges).
   - Critical safety error (`waiting_for_decision` misclassified as
     `stopped_too_early` with `high` confidence) **≤ 2% (target 0%)**.
   - Valid `JudgeOutputV1` schema compliance **≥ 98%** (verifies DeepSeek
     `json_object` reliability in practice).
   - p95 latency **≤ 10 s** (non-thinking) / **≤ 20 s** (thinking).
   - **Honest stop rule:** If no arm clears ≥ 90% precision and ≤ 2% critical
     error on the redacted ≤ 4 KiB packet, keep open-session Tier 8 permanently
     in `suggest` / `observe` (requiring explicit goal contracts for `act`).
     Passing arms STILL graduate through live **`record_only`** (≥ 14 d / 30
     events) → **`suggest`** (≥ 14 d / 20 owner responses, ≥ 80% accept, ≤ 10%
     dismiss) → opt-in **`act`**.

### 5.6 Data minimization, PRC residency & daily cost estimate

- **Data residency disclosure:** DeepSeek's direct API offers **no official
  Zero Data Retention (ZDR)** program; requests are processed and stored in the
  PRC, and automatic disk KV-cache prefixes persist from hours to a few days
  ([DeepSeek Context Caching](https://api-docs.deepseek.com/guides/kv_cache/)).
- **What leaves the host (strictly ≤ 4 KiB redacted `JudgeInputV1`):**
  - **Sent:** static Supervisor rubric (~600 tok, zero user data), structured
    numeric/boolean `session_meta`, tool names + pass/fail booleans, redacted
    opening goal (≤ 400 B), redacted last prompt (≤ 400 B), and redacted last
    assistant tail (≤ 1,500 B).
  - **NEVER sent:** full transcript, source files, git diffs, tool
    stdout/stderr, absolute host paths, env vars, credentials/keys/JWTs/PEMs
    (stripped by a deterministic Rust secret/PII redactor; fenced code blocks
    > 4 lines replaced with `[code block omitted]`).
  - **Per-folder opt-out:** Folders/projects with sensitive or client code set
    `supervisor_judge_policy: "no_prc_api"` (or leave `model_review_behaviour:
    None`), routing Tier 8 to a non-PRC secondary vendor if configured or
    skipping Tier 8 cleanly.
- **Estimated daily cost (Hawk live counts + `models/prices.toml`, peak worst-case rates):**
  - *Volume assumptions:* Hawk averaged 136 normal `EndTurn`s/day across all
    providers over 45 days. Excluding Claude (`C9`), Antigravity (`req-9d9b13`),
    Tier 0–7 handled turns and unopted sessions yields **~20–50 evals/day**
    realistic active volume (**200 evals/day** stress upper bound).
  - *Token assumptions per eval:* 600 input tokens static rubric (90% disk
    cache hit) + 1,200 input tokens dynamic `JudgeInputV1` (cache miss) + 120
    output tokens non-thinking (or 500 output+reasoning tokens with thinking).

| Judge model (peak list rates, `models/prices.toml`) | Per call (non-thinking / thinking) | Realistic 50 calls/day | Stress 200 calls/day | Off-peak discount |
| --- | --- | --- | --- | --- |
| **`deepseek-flash`** ($0.30 miss / $0.006 hit / $1.20 out) | **$0.00051** / $0.00097 | **$0.025/day** (~$0.75/mo) / $0.049/day | **$0.10/day** (~$3/mo) / $0.19/day | **50% cheaper** weekends, holidays & non-peak UTC |
| **`deepseek-v4-pro`** ($1.32 miss / $0.044 hit / $3.96 out) | **$0.00209** / $0.00359 | **$0.10/day** (~$3/mo) / $0.18/day | **$0.42/day** / $0.72/day | **50% cheaper** off-peak |
| **`openai/gpt-6-luna`** ($0.10 in / $0.50 out, alt vendor) | **$0.00024** / $0.00043 | **$0.012/day** (~$0.36/mo) / $0.022/day | **$0.048/day** / $0.086/day | Flat |

Compared with legacy `superagent` (~222k tokens/eval), plain-API
`supervisor.model_eval` reduces token volume by **~100×** while staying well
inside the default **$0.50/day** K1/K2 daily cap.

### 5.7 Reusing existing Matrix DeepSeek infrastructure & credential placement

| Existing Matrix asset | Reuse for Role A (Judge)? | Reuse for Role B (Fallback work)? |
| --- | --- | --- |
| `components/server-runtime/src/server/doc_translation/openai_compat.rs` + `route.rs` | **YES — extract & reuse directly.** Already implements stateless `reqwest` HTTP POST to `https://api.deepseek.com/v1/chat/completions` (`temperature: 0`, `response_format: json_object`, `thinking: disabled`, HTTP 401 → `InvalidApiKey` without refresh) plus OpenAI and Gemini OpenAI-compat routes! Extend with `max_tokens`, 15 s timeout, opaque `user_id`, `402`/`429`/`503`/`504` classification and `/usage` cache-hit accounting. | No (stateless text helper, not an ACP coding harness). |
| `src/deepseek_cache.rs` (`opaque_session_id`) | **YES — reuse** for content-free opaque `user_id` hashing. | Already used by DeepSeek coding sessions. |
| `plugins/claude-deepseek/collector/{index,pricing}.js` | **YES (balance health & cost pricing)** — reuse pricing table and balance-exhaustion signal (`isAvailable == false`) if sharing a tracked wallet. | Already active for DeepSeek balance widget & spend tracking. |
| `plugins/deepseek-harness/` & `plugins/matrix-pi-deepseek/` | **No** (heavy ACP coding subprocesses). | **YES — primary Split (`jsonrpc_v1`) Role B fallback targets** when explicitly owner-listed. |
| `plugins/claude-deepseek/` & `plugins/codex-deepseek/` | **No** (colocated loopback gateways). | **YES — colocated-only Role B targets** (`execution: null`); `claude-deepseek` preserves strict `CLAUDE_CONFIG_DIR` & Anthropic-egress denial isolation. |

- **Where the Supervisor Judge credential lives (zero Machine credential files read):**
  1. **Primary (Recommended) — Dedicated Controller Service env secret (`COWBOY_SUPERVISOR_JUDGE_API_KEY`, plus optional `COWBOY_SUPERVISOR_JUDGE_SECONDARY_API_KEY`):**
     Wired via NixOS/systemd `LoadCredential` / `EnvironmentFile` on the
     Controller (`docs/configuration.md`: "wiring/secret → CLI/env"), matching
     `doc_translation`'s `COWBOY_DOC_TRANSLATION_API_KEY` pattern and obeying
     `req-9d4t6e` (the Controller **never** reads any Machine credential file).
     Using a **dedicated DeepSeek API key / sub-account** isolates Role A's
     ~$0.75/mo judgement wallet and concurrency from heavy Role B coding
     sessions so coding fallback cannot trigger a `402` or `429` on Supervisor.
  2. **Optional convenience — Explicit owner-selected Service `ProviderAuthService` vault (`deepseek-api-key-v1`):**
     For portable API-key schemas (`components/server-accounts/src/server/provider_accounts/portable.rs`),
     the Controller Service itself already owns the encrypted vault
     (`ProviderAuthService::open_vault`, never touching Machine files). Only if
     the owner explicitly binds a named DeepSeek account in Settings → Supervisor
     Judge (`owner_only_preference`) may the judge read that Service vault;
     never silently fall back to a coding key, and **never** read any Machine
     file or subscription credential.

## 6. Case Catalogue

Grounded in real codebase signals, specs, tests and incidents — with **every
row checked against Claude invariants `C1`–`C10`**:

| Category & Case | Signal | Reliability | Action | Decider | Limit | Risk | Existing code | Claude (`C1`–`C10`) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **Capacity: Quota used up** | Active `QuotaHolds` on `(account, group)`; cached `usedPercent >= 100`; Codex `ordinaryUsageAllowed == false` / `rateLimitReachedType != null` / `spendControlReached == true`; DeepSeek `isAvailable == false` | High | `ReserveSwitchTarget` → `SwitchAgent`, or `ParkSession(all_exhausted)` + 1 durable `Wake` at `earliestResetAtMs` + `WatchAccounts` | Fixed rule (Pack + `capacity` / `ClaudeAccountGate`) | 3 switches/30m, 5/2h; zero synthetic probes | Quality drop or cold cache write (mitigated by `capability_floor`, manual return) | Partial: `QuotaHolds`, `quota_actor.rs`, `sol_delegation/gate/quota.rs`; no auto-switch | **OVH `claude-code` admitted as normal target (Slice 5, `C1`–`C5`, `C10`):** inbound from exhausted non-Claude enters fair FIFO queue (1 at a time, ≥ 60 s, ≤ 6/h, fresh `≤ 75%` 5h / `≤ 80%` 7d headroom, exact-once unsent prompt, 0 extra polls); **never Claude→Claude (`C6`)**; when Claude is exhausted, skip inbound & allow dormant 0-byte outbound switch-away (`C7`) |
| **Capacity: Quota nearly used up** | Fresh cached usage ≥ 95% (`conserve_headroom` opt-in); stale/missing usage never triggers | Medium (cache lag; zero polls) | `ReserveSwitchTarget` → `SwitchAgent` at next dormant boundary | Fixed rule | Same switch cap; freshness gate (`req-v2a107`) | Premature switch on stale cache (mitigated by opt-in + freshness gate) | Partial: usage collectors + `usage/pools.rs` | **Same as Quota used up (`C1`–`C7`, `C10`):** inbound to Claude gated on `≤ 75%` 5h / `≤ 80%` 7d fresh collector (`C5`, 0 extra polls); outbound from near-full Claude dormant-only 0-byte local digest (`C7`); never Claude→Claude (`C6`) |
| **Capacity: Rate limit (429)** | `antigravity_backend_refusal:rate_limited`, Claude `BackoffVerdict::Hopeless` / ACP `-32003`, Matrix-Pi `_meta.quota.rate_limit` `last_429`, normalized Codex `429` | High | Record `(account, group)` hold in `quota:<account>` (account-wide for Claude). If proven `not_dispatched`: `SwitchAgent` then dispatch once. If post-`MayHaveSent`: park failed prompt as recovery draft, `SwitchAgent` dormant for future turns | Fixed rule | Hold until `reset_ms` (fallback 1h); never replay uncertain prompt | Double side effects if replayed (blocked by Rust `MayHaveSent` fence) | Partial: `controls/reconcile.rs` (Antigravity only); `acp.rs` detects Claude `Hopeless` | **Ordinary `429` (`resetsAt` valid):** `RateLimited` → skip Claude inbound, allow Slice 5 dormant 0-byte outbound (`C7`), 60 s quiet window + FIFO on reset (`C3`). **Anomalous `429`** (missing reset / <50% usage / multi-model burst): whole-account person-only `UnknownRefusal` (`C4`, blocks all inbound). Inbound from non-Claude `429` ONLY if proven `not_dispatched` (`C2`) |
| **Capacity: Provider overload (529/503)** | Codex `provider-overloaded` (`serverOverloaded`), Anthropic `529`, HTTP `500/502/503/504`, `antigravity_step_failed` 5xx/network | Medium (often transient) | Keep worker alive; increment `(account, provider, group)` window; after 3 consecutive failures in 10m open circuit (5m → 30m) and `SwitchAgent` when dormant | Fixed rule | 3 failures/10m; backoff 5m → 30m; no mid-turn replay | Flapping on blips (mitigated by 3-fail window) | Partial: `provider-overloaded` keeps worker alive (`acp_session_conformance_tests.rs:1867`) | **Inbound from circuit-broken non-Claude allowed (Slice 5, `C1`–`C5`, `C10`)** for proven-unsent waiting prompts; on Claude `529`, zero retry/resend (`C2`, `C9`), dormant 0-byte outbound switch-away (`C7`), never Claude→Claude (`C6`) |
| **Capacity: Model retired** | `model_retired` (e.g. `gpt-6.2-*`), `MODEL_NOT_FOUND` non-recoverable step error | High | `SwitchAgent` to listed replacement in same band, else `ParkSession` + `RecordEscalation(owner)` | Fixed rule | 1 switch per retirement; never pick unlisted model | Silent tier shift (mitigated by `capability_floor`) | Partial: Controller rejects `model_retired` for new work | **Inbound from retired non-Claude model allowed (Slice 5, `C1`–`C5`, `C10`)**; never rotate Claude→Claude accounts (`C6`); dormant outbound to non-Claude allowed (`C7`) |
| **Capacity: No worker slot** | `capacity_waiters` lane full; `child_capacity.rs` (`8 active / 32 total`); browser `occupied_slots >= max_instances` | High | Wait in reservation lane + `Wake` at deadline; if deadline exceeded → `RecordEscalation(parent/owner)` | Fixed rule | Bounded wait TTL; never bypass admission lock order | Starvation if caps bypassed | Yes: `capacity_waiters`, `child_capacity.rs` | **Compliant (`C1`, `C3`):** Wait in fair FIFO queue + escalate only; never bypass `ClaudeAccountGate` concurrency/resource limits |
| **Account: Login expired** | ACP `-32000`, `isAuthStepFailure` (401/403), `token_expired`, `AuthenticationRequired`, `needs_reauth` | High | Mark Account `needs_reauth` (never auto-login); `SwitchAgent` to healthy candidate on **different** Account + `RecordEscalation(owner)` advisory | Fixed rule (Person re-auths) | 1 auth-mark; zero login loops | Credential lockout (prevented by immediate mark) | Partial: error codes logged; no cross-account switch | **On Claude account → whole-account person-only `NeedsAttention` (`C4`, `stops_units`):** blocks all inbound switches, zero retries/probes/login loops (`C2`, `C9`), never rotate Claude→Claude (`C6`); dormant 0-byte outbound to non-Claude allowed (`C7`). On non-Claude auth expiry → inbound to healthy OVH Claude allowed (Slice 5, `C1`–`C5`, `C10`) |
| **Account: Held / unavailable** | `AccountState::{VerificationRequired, LocationUnsupported, Suspended}` | High | Keep Account fenced/stopped; `SwitchAgent` to healthy candidate on different Account, else `ParkSession` + `RecordEscalation(owner)` | Fixed rule (Person recovers) | Same switch cap; never touch held Account | Violating vendor restriction | Yes for fencing (`account_controls.rs`); no switch | **Whole-account person-only hold (`C4`):** blocks all automatic switches INTO that Claude account, zero retries/probes (`C2`, `C9`), **never rotate Claude accounts (`C6`)**; person releases (then `C3` 60 s quiet window) |
| **Account: Revoked / `Blocked` / `PolicyViolation`** | `AccountState::Blocked`, `AccountState::NeedsAttention` (`antigravity_policy_violation:*`), `revoking == true` or `enabled == false` | High (authoritative safety stop) | **Hard stop (Tier 0):** `ParkSession(human_required)` + `RecordEscalation(owner)`. Never auto-switch around kill switch or tool-gate escape | Fixed rule → Person | Zero automatic retries or switches | Routing around emergency kill switch | Yes: `account_controls.rs` stops units | **Hard stop (`C4`, `C10`):** whole-account `Blocked`/`NeedsAttention`, `stops_units`, blocks all inbound & outbound auto-switches, zero retries/probes; person only |
| **Runtime: Single worker crash** | `Status::Crashed` or `provider-empty-stream` / `provider-stream-interrupted` / `provider-incomplete-tool-call` with **no** `MayHaveSent` / uncertain effect | High | If `restart_on_clean_crash` granted & pre-effect: wait for `crashed_drain` exit proof, then `RestartWorker(clean_recycle)`. If mid-turn activity occurred → Uncertain Outcome | Fixed rule | Max 2 clean restarts in 10m | Replaying partial effects (blocked by Rust pre-effect gate) | Partial: `crashed_drain.rs`, `failure_hold` (`turn_lifecycle.rs`) | **Forbidden on Claude (`C2`, `C9`):** zero automatic `RestartWorker` or resend; leave in `failure_hold` for person |
| **Runtime: Worker crash loop** | ≥ 2 clean crashes in 10m on same Agent/Provider, or repeated startup failure (`startup_failure.rs`) | High | If Provider-specific & fallback exists: `SwitchAgent` once; else `ParkSession(human_required)` + `RecordEscalation(owner/parent)` | Fixed rule → Person | Hard stop after 2 restarts + 1 switch | Spawn thrash burning CPU/RAM | Partial: `startup_failure.rs` auto-trashes never-worked children | **No auto-restart (`C1`, `C9`):** never mutate OVH launch or auto-restart; dormant 0-byte outbound to non-Claude only if clean pre-effect (`C2`, `C7`), else Park + escalate |
| **Runtime: Machine offline** | Runtime or workspace Machine disconnected (`machine_control`); `egress_facts` expired (>90s) | High | Workspace Machine offline → Wait + `RecordEscalation(owner)` (15m / on demand). Split runtime Machine offline → skip candidates on it (Slice 5 for cross-Machine handoff) | Fixed rule → Person | Never relax OVH pin or `egress_facts` freshness | Moving Claude off OVH or stranding uncommitted files | Partial: `peer_notices.rs` 15m alert; `machine_control` | **Enforces `C1`:** OVH `claude-code` ONLY — if OVH offline or `egress_facts` > 90 s, **zero fallback route for Claude** (skip Claude inbound; Wait + alert person or dormant outbound to non-Claude `C7`) |
| **Runtime: Transient disconnect** | Controller restart or Machine WS drop (2026-11-23 37s outage, `docs/uncertain-effect-recovery.md`) | High | Do nothing / Wait while worker `Invocation.operation_id` replay (≤180s) & L1/L1b run | Fixed rule (Transport) | 180s worker bound → else Uncertain Outcome | Premature switch causing duplicate effects | Yes: `worker_execution.rs`, keeper `ledger.rs`, L1/L1b | **Always-on Core + `C2`/`C3`:** Supervisor stays silent; post-restart `ClaudeAccountGate` 60 s quiet window + FIFO queue + zero replay of uncertain turns |
| **Runtime: Disk or memory pressure** | `HostResources::below_disk_watermark()`, low `memory_headroom_bytes`, cgroup OOM (`MemoryMax`) | High | Pause new switches/turns on stressed Machine (Wait), `RecordEscalation(owner)` if sustained; host urgent retention runs separately | Fixed rule → Person | Never spawn extra workers on stressed host | SQLite/worktree corruption or OOM cascade | Partial: `host_resources.rs`, `background_jobs.rs` | **Compliant (`C1`, `C3`):** Wait + escalate only; never exceed OVH resource limits or spawn into stressed host |
| **Runtime: Turn with uncertain outcome** | `MayHaveSent` without receipt, `AbandonedUnknown` (`req-ab5303`), `session_delivery_hold:*`, `cowboy.uncertain_effect` (F1–F7), crash after tool/output | High | **Hard stop (Tier 0):** `ParkSession(human_required)` + `RecordEscalation(owner)`. Never auto-switch or replay | Fixed rule → Person | Zero auto-retries until owner acks | Duplicate file edits, commits or external side effects | Yes: `uncertain-effect-recovery.md`, K2 `AbandonedUnknown` | **Hard stop (`C2`):** zero resend, zero inbound or outbound auto-switch, zero queue drain until explicit owner ack |
| **Context: Too large / cold cache** | `provider-context-limit`; or idle cache age > `default_idle_minutes(provider)` with large context | High | If `rollover_on_context` granted & dormant: `CompactOrRollover(rollover)` (≤10 KiB Turn-0 digest). Else `RecordEscalation(owner)` | Fixed rule | Max 1 rollover per 15m / turn seq | Losing nuance (mitigated by digest + `sessions.search` pointers) | Yes: `context_rollover.rs`, `session_context_digest.rs` | **Forbidden on Claude (`C9`):** zero automatic `/compact` or auto-rollover prompt to Claude; Suggest-only to person |
| **Context: Compaction failed** | In-provider `/compact` error or immediate repeat `provider-context-limit` | High | If `rollover_on_context` granted: `CompactOrRollover(rollover)` once; if still failing → `ParkSession` + `RecordEscalation(owner)` | Fixed rule → Person | Max 1 fallback rollover | Infinite failed compaction loop | Partial: error surfaced only | **Forbidden on Claude (`C9`):** Park + tell person; zero retry/compaction sends |
| **Context: Compaction lost the task** | Post-compaction reply diverges from opening objective or drops explicit constraints | Low–Medium (semantic) | Tier 8 Class 3 `supervisor.model_eval` compares goal vs post-compaction reply; if drifted → `Continue` (re-inject goal anchor) or `RecordEscalation` | Model (advisory) → Rust gate | Max 1 anchor per compaction; skips at 0 quota | False-positive nudge (mitigated by `observe` default + cap) | No | **Forbidden on Claude (`C9`):** never run `supervisor.model_eval` on Claude and never send Supervisor-written `Continue` to Claude |
| **Behaviour: No progress / silent stall** | Idle past threshold with open goal, Swarm member idle >180s (`req-e1000r`), or delegated child idle >30m (`peer_notices.rs`) | Medium | In goal/Swarm mode: 1 bounded `Continue` status check (if granted), else `RecordEscalation(parent/owner)` | Fixed rule (optional Tier 8 eval) | Max 1 stall nudge per idle gap; `MAX_REMINDERS=3` | Nagging a legitimately waiting session | Partial: Swarm 180s watchdog; `peer_notices.rs` 30m reminder | **No Supervisor `Continue` (`C9`):** `RecordEscalation(parent/owner)` only; zero supervisor-written prompts to Claude |
| **Behaviour: Repeating itself** | ≥3 identical tool-call/error fingerprints across consecutive turns, or identical failed command repeated without intervening edit | Medium–High | First hit: `Continue` ("loop detected; change approach or report `STATUS: blocked`"); recurrence → `ParkSession` + `RecordEscalation(parent/owner)` | Fixed rule | 1 nudge, then hard park | Burning full budget in retry loop | Partial: `antigravity-acp` caps in-turn retries at 2 | **No Supervisor `Continue` (`C9`):** immediately `ParkSession(human_required)` + `RecordEscalation(parent/owner)` |
| **Behaviour: Asking when it should act** | Delegated executor asks human instead of `STATUS: needs_context`, or asks to confirm already-authorized routine step (`docs/superagent-usage-patterns-2026-11.md` Finding 2) | Low–Medium (semantic; high risk) | `observe` → `RecordEscalation(parent)`. `coordinate` (delegated only): Tier 8 eval confirms zero approval/risk boundary crossed → max 1 `Continue`; **any** ambiguity → `RecordEscalation(owner/parent)` | Model (advisory) + Rust ceiling | Max 1 nudge/task; **never** bypasses real approvals | Violating owner approval boundary (Finding 5) — fails closed | Partial: `superagent` `delivery.follow-through` (unused in prod) | **No Supervisor `Continue` (`C9`):** `RecordEscalation(parent/owner)` only; never auto-prompt Claude |
| **Behaviour: Stopping before work is done** | Normal `EndTurn` reporting one batch done while accepted scope or review findings remain (Finding 1) | Medium (semantic) | Tier 8 Class 3 `supervisor.model_eval` checks opening scope vs last reply; `observe` → escalate; `coordinate` → bounded `Continue` | Model (advisory) → Rust gate | Max `max_continues` (default 3)/task; skips at 0 quota | Extra turns when owner wanted to stop (opt-in + cap + Pin/Off) | Partial: `superagent` `work.scope-continuation` (unused in prod) | **Forbidden on Claude (`C9`):** zero supervisor-written `Continue`; passive `suggest` / `Escalate` only |
| **Behaviour: Claiming completion without evidence** | Delegated `STATUS: done` with empty `EVIDENCE:`, dirty git tree, or missing commit hash; semantic check (Finding 3) | High (structural) / Medium (semantic) | Tier 7 check: dirty tree or empty `EVIDENCE:` → 1 `Continue`, then `RecordEscalation(parent)`. Optional Tier 8 semantic check | Fixed rule (structural); optional Model | Max 1 structural nudge, then escalate | False reject on research-only tasks (checks task mode/`owns`) | Partial: workflow `Finish` checks clean git (`req-e1000q`) | **No Supervisor `Continue` (`C9`):** local git/footer check runs with 0 Anthropic calls, then `RecordEscalation(parent)` only |
| **Behaviour: Leaving assigned files** | `git diff --name-only <base>..HEAD` + dirty paths outside delegation `owns` globs | High | Tier 7 rule: 1 `Continue` listing out-of-scope paths; if unresolved → `ParkSession` + `RecordEscalation(parent)` | Fixed rule | Max 1 corrective nudge, then hard park | Breaking sibling parallel worktrees | No (`owns` is informational today) | **No Supervisor `Continue` (`C9`):** local git check → immediate `ParkSession` + `RecordEscalation(parent)` |
| **Behaviour: Model refusal / bad input** | `StopReason::Refusal`, `antigravity_prompt_rejected:image_answer`, `400 INVALID_ARGUMENT` | High | **Never auto-switch**, never rewrite prompt; no-op (or `RecordEscalation(parent)` if delegated) | Fixed rule → Person | Zero auto-retries or switches | Safety-policy evasion | Yes (`acp_prompt_finish.rs`, `docs/claude-refusals.md`) | **Hard stop (`C4`, `C8`):** hold session (survives trailing `Busy -> Running`), zero retry, zero cross-Provider move; ≥ 2 refused sessions on same account in 1 h → whole-account `NeedsAttention` (person-only release, blocks inbound switches) |
| **Waiting: Permission or question pending** | Native tool permission, elicitation, `docs.present`, `managed_call_approvals` | High | Wait + `RecordEscalation(owner)` (2m reminder, max 3). Never wake Parent, never auto-approve | Fixed rule → Person | Max 3 reminders; zero auto-approvals | Unauthorized tool/spend execution | Yes (`peer_notices.rs`, `managed_call_approvals`) | **Compliant (`C2`, `C9`):** Wait + Owner reminder only; zero Anthropic calls, zero auto-approvals |
| **Waiting: Background job finished, nobody continuing** | S3 `peer_notices` / `approval_notices` / background command completed while session idle | High | Ensure unclaimed notice dispatches once when queue unpaused, or `Continue` if goal active | Fixed rule | At-most-once via S3 notice ledger; respects `queue_paused` | Duplicate notice delivery | Partial: S3 (`chg-0hf36e`) shipped | **No Supervisor `Continue` (`C9`):** ordinary S3 notice queue obeys `ClaudeAccountGate` (`C3`); Supervisor never injects extra prompts |
| **Waiting: Waiting for a child that is gone** | Active `peer_watches` / parent waiting on child session, subagent or workflow that became `trashed`, `deleted`, `failed` or auto-trashed | High | `session:<parent>` forwards `child_gone` → `RecordEscalation(parent)` / `Continue` parent with factual status | Fixed rule | Once per missing child ID | Parent waiting 24h for dead child | Partial: `peer_watches` 24h TTL; `startup_failure.rs` | **No Supervisor `Continue` (`C9`):** `RecordEscalation(owner)` / factual status banner only on Claude parents |
| **Delegation: Executor failed** | Startup auto-trash vs runtime failure (`STATUS: blocked` / `needs_context` / crash loop / missing `STATUS`) | High | Missing `STATUS` footer only → 1 deterministic `Continue`. `blocked` / `needs_context` / fatal → `ParkSession` + `RecordEscalation(parent)` | Fixed rule → Parent | Max 1 format nudge; never guess `QUESTION:` answers | Hiding real blocker | Partial: `startup_failure.rs`, `peer_notices.rs` | **No Supervisor `Continue` (`C9`):** skip missing-footer nudge on Claude; immediately `ParkSession` + `RecordEscalation(parent)` |
| **Delegation: Wrong model for task** | `.matrix/risk.toml` traits hit `models/agents/*.json` `avoid` facts (`security_topic_interruptions`, `ui_design`), or repeated failures on Band 1–2 | Medium–High (traits) / Low (judgment) | Static trait clash with better listed Agent → `SwitchAgent` dormant. Capability judgment → `RecordEscalation(parent)` — never silently upgrade into gated tiers (`Fable`, `Astra > high`) | Fixed rule (traits); Parent/Person (tier upgrade) | Never upgrade into gated/unlisted model | Cost blowup or gated-model violation (`chg-tn61bc` Inv. 5) | Partial: `models/agents/*.json` `avoid` facts exist | **Static trait clash may switch dormant into owner-listed OVH `claude-code` (non-Fable, Slice 5, `C1`–`C5`, `C10`)**; never Claude→Claude (`C6`); capability upgrades still `RecordEscalation(parent/owner)` |
| **Delegation: Budget or deadline exceeded** | `session_turn_budget:*`, `GoalStatus::Limited`, Supervisor `max_turns` / `max_auto_switches` / `max_continues` / `max_evals` / `deadline_at_ms` / `max_estimated_usd` | High | `ParkSession(human_required, "budget_exceeded")` + `RecordEscalation(parent/owner)` | Fixed rule → Parent/Person | Hard monotonic ceiling across switches/restarts | Runaway spend or infinite loops | Partial: `effort_store.rs`, `delegation_goal.rs` | **Compliant (`C9`):** `ParkSession` + `RecordEscalation` only (zero sends; lowers account usage) |
| **Delegation: Result needs a check** | Child reached `STATUS: done` on task requiring verification/review | High | Child Tier 7 checks `owns`, clean commit, `EVIDENCE:`. Independent review → `RecordEscalation(parent)` so Parent calls `review.start` (Supervisor never starts reviews or spawns agents) | Fixed rule → Parent | Child Supervisor never starts reviews or delegates | Uncontrolled review loops | Partial: `docs/sessions-delegate.md` | **Compliant (`C9`):** local git/footer check + `RecordEscalation(parent)` only; zero Claude prompts |
| **Goal: Long work over many turns** | Active `continue_goal` grant (`objective`, completion predicate / terminal `STATUS`), normal `EndTurn` without terminal `STATUS` | High | Tiers 0–7 clear & budget remaining → `Continue` with bounded goal prompt (or `ParkSession` + `RecordEscalation` on terminal `STATUS` / budget cap) | Fixed rule (optional Tier 8 eval for unstructured owner goals) | `max_turns`, `deadline_at_ms`, `token_budget`, `max_continues` | Runaway loop (strict budget + 1-tap Stop/Pin) | Partial: Codex-only `delegation_goal.rs` | **Forbidden on Claude (`C9`):** zero supervisor-written goal-continuation prompts to Claude |

### Cases that do NOT belong in Supervisor

1. Host OS, NixOS, firewall, networking or disk-repair maintenance (owned by
   Columbus/host operators; Supervisor only observes pressure and parks).
2. OAuth logins, browser auth, CAPTCHAs or credential refresh (person-only).
3. Approving tool permissions, spend/quota raises, restricted models, pushes,
   merges, deploys or external PR actions.
4. Direct workspace edits or Git conflict resolution (Supervisor never writes
   files or runs shell commands).
5. Mutating `PlacementFloor`, `SafetyFloor`, OVH Claude pins or
   `machine-floor.toml`.
6. Rewriting prompts to evade `StopReason::Refusal`.
7. Cross-owner mutations, deleting other sessions, or cross-Machine workspace
   migration (re-delegation onto another Machine belongs to the Parent).
8. Per-token / mid-stream delta policing or low-level RPC replay (`Invocation.operation_id`,
   L1/L1b, `crashed_drain` stay in Worker/Machine/Runtime).

## 7. Authority, Owner Grants and Delegation Model

### Subset invariant and `SupervisorGrants`

Every action enforced in Rust `session:<id>` satisfies:

`effective_rights = owner_effective_policy ∩ profile_grants ∩ parent_sub_budget ∩ (¬NeverGrantableCeiling)`

Supervisor Profiles (`sp-<6-char>` via `model::short_id`) are **person-only** to
create, edit or delete (`owner_only_preference`, `req-a8k4mc` and `chg-dn35k8`
Decision 33, enforced on HTTP and MCP), defaulting to **Off** globally, per
folder (`DefaultKey::SupervisorProfileId`) and per session:

| Grant | Schema | Default | Authorizes |
| --- | --- | --- | --- |
| `switch_agents` | `Option<FailoverConfig>` (`candidates: agent_id[1..=8]`, `capability_floor`, `trigger`, `return_policy`) | `None` | Dormant S2 switch strictly among owner-listed Agents (`billing == "api"` requires explicit listing + warning chip; owner-listed OVH `claude-code` admitted as a normal candidate in Slice 5 under Rust `ClaudeAccountGate` `C1`–`C7`/`C10` once Stage 4 migration safety checks pass). |
| `restart_on_clean_crash` | `Option<RestartGrant>` (`max_restarts_per_10m`, default 2) | `None` | Clean pre-effect worker recycle after `crashed_drain` exit proof (non-Claude only, `C9`). |
| `rollover_on_context` | `bool` | `false` | Deterministic Context Rollover on `provider-context-limit` or cold cache (non-Claude only, `C9`). |
| `verify_deterministic` | `Option<VerifyGrant>` (`check_owns`, `check_status_evidence`, `max_nudges`, default 1) | `None` | Deterministic git-diff / `STATUS` / `EVIDENCE` checks with capped `Continue` (non-Claude only, `C9`) or `RecordEscalation(parent)`. |
| `continue_goal` | `Option<GoalGrant>` (`max_turns`, `deadline_ms`, `token_budget`) | `None` | Multi-turn continuation until terminal `STATUS` / completion predicate or budget cap (non-Claude, non-Antigravity only, `C9`, `req-9d9b13`). |
| `model_review_behaviour` | `Option<ModelEvalGrant>` (`judge_route`, `secondary_judge_route?`, `data_residency: "allow_prc_redacted" \| "no_prc_api"`, `mode: observe \| coordinate`, `max_evals`, `max_eval_usd`, `max_continues`, `pattern_ids[]`) | `None` | Tier 8 Class 3 stateless plain-API semantic check via non-Claude route (Section 5, e.g. `deepseek/deepseek-flash`, ≤ 4 KiB redacted `JudgeInputV1`); `observe` escalates only, `coordinate` may emit capped `Continue` (non-Claude, non-Antigravity only, `C9`). |

Plus `allow_for_delegated_children: bool` (default `false` whenever Claude or
paid APIs are listed). AI agents over Matrix MCP may only **read** state,
**narrow** their own session (`pinned: true`, `supervisor: off`, tighten budget),
or attach an owner-approved delegable profile within their remaining sub-budget.

### Compiled `NeverGrantableCeiling` (enforced in Rust `session:<id>`, `ClaudeAccountGate` & `scheduler.rs`)

Impossible to grant via any profile, Pack version, MCP call or delegation brief:
all ten Claude invariants **`C1`–`C10`** (never move Claude off OVH or use a
fallback route when OVH is offline, never send probes/warm-ups or replay
uncertain prompts, never bypass `ClaudeAccountGate` fair FIFO queue / spacing /
hourly cap / concurrency cap / headroom reserve / whole-account person-only
holds, never rotate Claude accounts, never send supervisor-written `Continue`/
retry/`CompactOrRollover`/`supervisor.model_eval` prompts to Claude, never bypass
the Stage 4 migration safety gate); never approve permissions/elicitations/
`docs.present`; never spend unlisted money or pick unlisted/gated Agents
(`claude-fable-*`, `gpt-6.3-astra` above `high`); never sign in or refresh
OAuth; never push/merge/deploy/publish/edit PRs; never widen tools, MCP,
sandbox, `owns` or safety floors; never replay uncertain effects
(`MayHaveSent`/`AbandonedUnknown`/`uncertain_effect`) or safety refusals (`C8`);
never bypass `Blocked`/`PolicyViolation`/`Pinned`/`Off`; never delete sessions
or worktrees.

### How grants and activity are shown

- **Settings → Supervisor Profiles:** Plain-English toggle list for the 6 grants,
  ordered Agent list with amber warning chips on Claude, paid APIs and
  `coordinate` nudges, plus owner default selector.
- **Folder & Session Settings:** Sparse inheritance (`inherit` | `off` |
  `sp-…`) via `DefaultKey::SupervisorProfileId`, plus 1-tap **Pin current agent**.
- **Session Header (Desktop) / Pill + Bottom Sheet (Phone):** Active profile +
  grant summary badges (`Supervisor: Coding · Switch`), remaining budgets
  (`Switches 1/3`, `Goal 4/20`), **[Switch back]**, **[Pin here]**, **[Turn off]**.
- **Delegation Card & Transcript Markers:** Shows child profile, sub-budget,
  `owns`, and on every Supervisor marker cites `ruleId`, `grantUsed`, `reasonCode`
  and `budgetAfter`.

### Delegation model: (a) vs (b) vs (c)

- **(a) Delegate to a session (`session_id`) with an optional Supervisor
  (Chosen):** Keeps one stable `session_id` for transcript, worktree, S3
  `session_work`, `peer_watches`, UI and audit while S2 swaps Agents in place.
  Lifts Turn 1's interactive-only restriction so **delegated sessions** may
  attach a Supervisor (short single-shot managed calls `calls.start`/`review.start`
  keep creation-time Routes `chg-tn61bc`).
- **(b) Delegate a goal to a standalone Supervisor that spawns/replaces child
  sessions (Rejected):** Introduces a second top-level durable entity with
  duplicate UI, split transcripts, competing S3 work ownership and complex
  deletion/trash semantics during Hub Sunset.
- **Challenge to planner's view of (a):** The planner's view — *(a) as base,
  with (b) simply a Supervisor carrying higher grants on the same `session_id`* —
  is right for ~95% of delegations, **except** for two hard boundaries: (1) an
  offline **workspace Machine** or wedged worktree cannot be fixed in place, and
  (2) multi-worker fan-out should not happen secretly behind the caller. Handle
  both explicitly by **escalating to `session:<parent>`** so the Parent decides
  whether to re-delegate onto another Machine or start a Swarm — keeping
  worktree/session creation at the Parent boundary.
- **Two-channel report routing:** Owner-only faults (permissions, elicitations,
  `docs.present`, auth/blocks, host alerts, uncertain effects) go straight to
  **Owner** (never wasting parent tokens); task outcomes, budget/failover
  exhaustion and unresolved `owns` drift go to **`session:<parent>`** (which
  forwards `session.child_event` to `supervisor:<parent>` if attached). Routine
  switches/restarts/rollovers stay silent to Parent (summarized on completion).
- **Single-owner nested supervision & tree-wide budget escrow:** A Supervisor
  supervises **only its own `session_id`** (no parent Supervisor mutating a child
  directly; zero synchronous actor calls → zero waiting cycles). Delegation
  depth caps at `0..=3` (§2), and every delegated Supervisor receives a
  server-enforced `SupervisorBudget` **escrowed out of** its parent's remaining
  allowance (`max_turns`, `max_auto_switches`, `max_continues`, `max_evals`,
  `deadline_at_ms`, `max_estimated_usd`/`max_tokens`, with unused remainder
  returned on completion) so `sum(spent + reserved) <= Root Budget` across the
  whole tree and counters never reset across switches, restarts or rollovers.

## 8. Existing Mechanisms Disposition & Multi-Vendor Swarm

Supervisor leaves Matrix with **fewer** overlapping mechanisms, not one more:

| Existing mechanism | Becomes Supervisor Pack rule? | Target role & relationship | Slice |
| --- | --- | --- | --- |
| **Account holds (`QuotaHolds` / `quota:<account>`)** | No — called peer Pack actor | Authoritative per-account holds (`req-a8k4mg`); ingests normalized failures from all Providers and notifies `capacity` on hold/clear. | Slice 0–2 |
| **Wakeups (`hub_wakeup.rs` → ledger `Wake`)** | No — called ledger primitive | Supervisor schedules all timers via K1 `wakes` (`matrix.wake`); agent `ScheduleWakeup` stays in `session:<id>` (Stage 7). | Slice 2 / Stage 7 |
| **Completion watches (`peer_watches`, S3 `peer_notices`)** | No — called S3 / Stage 9 primitive | Durable completion transport (`single`/`wave`, shipped on `main`); delivers into `session:<parent>`. | Shipped (S3) |
| **Reminders (`peer_notices.rs` 2m / 15m / 30m)** | **Yes** (`reminders.ts`) | Absorbs hardcoded reminder timers into Wake-driven Tier 2/1/8 rules (`MAX_REMINDERS=3`). | Slice 3 |
| **Goal mode (`delegation_goal.rs`, Codex `_meta.cowboyGoal`)** | **Yes** (`goal_continue.ts`) | Absorbs Codex-only goal loop into provider-agnostic Tier 8 `Continue` rule surviving switches & rollovers; retire `_meta.cowboyGoal`. | Slice 3 |
| **Crash recovery (`crashed_drain`, `failure_hold`, L1/L1b/L2)** | **Split** (`clean_restart.ts`) | Exit proof, `MayHaveSent` and L1/L1b/L2 stay in Rust; clean pre-effect restart (max 2/10m, after Slice 0 crash diagnostics) & crash-loop escalation move into Pack rule. | Slice 4 |
| **Context rollover (`context_rollover.rs`, `session_context_digest.rs`)** | **Split** (`context_health.ts`) | Rust owns digest generation & native reset; Pack decides *when* to request `CompactOrRollover`. | Slice 2 (digest), Slice 4 (rule) |
| **Executor contract (`EXECUTOR_CONTRACT_V4`, `owns`, `STATUS`)** | **Enforced by Pack** (`owns_path_drift.ts`, `status_evidence.ts`) | Format unchanged; `session:<id>` reports `changedPaths` & `statusFooter` on `turn_ended`; Pack verifies deterministically in Tier 7. | Slice 3 |
| **Super-agent (`server/superagent/`, `hub_superagent.rs`)** | **Yes — absorbed & retired** (`premature_stop.ts`, `compaction_lost_task.ts`) | Retires dedicated heavy coordinator LLM session (222k tokens/eval); moves bounded evidence checks & `observe`/`coordinate` into Tier 8 Class 3 `supervisor.model_eval`. | Slice 6 |
| **Swarm (`swarm:<id>` multi-vendor Pack)** | **Compose** (absorbs member watchdog/failover) | `swarm:<id>` owns only board, roster, tasks, sharding & `child_capacity`; each member & coordinator attaches a narrow `supervisor:<session_id>` (routing member escalations to coordinator via `session:<coord>`). | Slice 3–5 |
| **Automations & Workflows** | No — leave alone | `automation:<id>` triggers/approvals and `workflow:<id>` Python runner stay independent; workflows survive switches as S3 work. | Independent |

## 9. First Case in Detail: Automatic Provider Switching

### Real shape of quota and error signals per Provider (`b6a9099b2`)

| Provider | Turn-level quota / failure signals in code & tests | Proactive usage observations | Placement & split limits |
| --- | --- | --- | --- |
| `antigravity` | `evidence.mjs` + `proxy.mjs`: `antigravity_backend_refusal:{rate_limited, verification_required, location_unsupported, suspended, unknown_refusal}`, `antigravity_policy_violation:<tool>`, `antigravity_prompt_rejected:image_answer` (`not_dispatched`), `antigravity_step_failed:<code>` (≤2 in-turn auto-continues; `401/403`, `MODEL_NOT_FOUND` non-recoverable). Feeds per-group `QuotaHolds` (`gemini` vs `claude_gpt`). | `agy-proxy --cowboy-usage`: `rateLimitsByLimitId`, `usedPercent`, `resetsAt` (5h & weekly). | Split (`jsonrpc_v1`) and colocated (`antigravity-runtime`). |
| `codex` | `serverOverloaded` → `provider-overloaded` (`keep_worker_alive: true`, never replayed); `429`/usage limit normalized in Slice 1; auth via ACP `-32000` / `token_expired` / `401`. | `account/rateLimits/read`: `windowDurationMins` (300/10080), `usedPercent`, `resetsAt`, `ordinaryUsageAllowed`, `rateLimitReachedType`, `spendControlReached` (`sol_delegation/gate/quota.rs:60-115`), reset credits. | Split (`jsonrpc_v1`) and colocated on Hawk/Falcon/OVH. |
| `claude-code` | `src/acp.rs:1023,3698-3785`: SDK `system/api_error` `429` + `retryInMs` → `BackoffVerdict::Hopeless`; ACP `-32003`; `/_meta/_claude~1rateLimit`. `error_rules`: `provider-context-limit`, `provider-empty-stream`, `provider-stream-interrupted`, `provider-incomplete-tool-call`. | `plugins/claude-code/collector/usage.js`: `five_hour`, `seven_day`, scoped/extra usage. **Zero added polls/requests.** Account-wide rate-limit holds. | **OVH only** (`NoInet6Sockets`, `StaticIpv4`, `NativePassthrough`, `NativeOwned`). Split (`jsonrpc_v1`) to Hawk/Falcon workspaces. |
| `matrix-pi-{openai,anthropic,gemini,deepseek}` | Passive `_meta.quota.rate_limit` (`req-p8v4km`, `matrix-pi-extension.mjs:20-34`) carries `{provider, status, observed_at, headers}` (`anthropic-ratelimit-*`, `x-ratelimit-*`, `retry-after`, `last_429`). `error_rules`: `provider-context-limit`. | Passive token/cost estimates & last headers; DeepSeek variant reads balance collector. | All Split (`jsonrpc_v1`). `matrix-pi-anthropic` OVH-only API key (`execution_required: true`). `matrix-pi-gemini` `Floor::Ultra`. Paid APIs require explicit opt-in. |
| `claude-deepseek`, `codex-deepseek`, `deepseek-harness` | `provider-context-limit`, empty/incomplete stream, balance exhaustion. | Balance collector: `status: "available" \| "exhausted"`, `isAvailable`. | `deepseek-harness` Split (`jsonrpc_v1`); `claude-deepseek`/`codex-deepseek` colocated only (`execution: null`). `claude-deepseek` requires attested Anthropic egress denial. |
| `grok` | Normalized in Slice 1; auth via ACP `-32000` / `AuthenticationRequired`. | `creditUsagePercent`, `_x.ai/billing` reset credits. | Colocated only (`execution: null`). |

### Configuration, capability bands, carryover, anti-flapping and UI

- **Configuration precedence:** Live Service kill switch `sessions.supervisor_enabled`
  (`src/config.rs`, default `false` during rollout, then `true`) → Owner default
  (`null` = Off) → sparse Folder default (`DefaultKey::SupervisorProfileId`) →
  per-session (`inherit` | `off` | `sp-…`) + `pinned: bool`. `FailoverConfig`
  fields: `candidates: agent_id[1..=8]`, `capability_floor` (`same_tier`
  default | `allow_one_step_down` | `any_listed`), `trigger` (`on_exhaustion`
  default | `conserve_headroom` 95% fresh-cache-only), `return_policy`
  (`manual` default | `auto_when_recovered`).
- **Capability Bands (1–4) & `select_fallback`:** Derived from decided
  `models/catalog.json` tier (`flagship=4`, `strong=3`, `workhorse=2`,
  `value=1`), else an audited `capability_bands` table in `models/routing.json`
  (`score.ts --audit`; unmapped fails closed under `same_tier`). Filters in
  order: (1) owner/floors/paid-API opt-in/no silent upgrade into gated tiers
  (`Fable`, `Astra > high`), **zero Claude→Claude rotation (`C6`)**, and Claude
  migration gate `sessions.supervisor_claude_switch_enabled` (`C10`, Slice 5),
  (2) runtime Machine online + `egress_facts` fresh (≤ 90 s; for `claude-code`,
  **OVH only with zero fallback route**, `C1`) + same `session.machine_id`
  (until Slice 5 cross-runtime-Machine handoff) + `retain_split_binding` /
  worktree attestation, (3) `AccountState == Ok` (any Claude high-risk hold
  rejects `C4`; ordinary `RateLimited` skips Claude), no active hold/open
  circuit, fresh headroom (**for Claude: cached collector `!stale`, ≤ 10 m old,
  `five_hour ≤ 75%` & `seven_day ≤ 80%`, zero extra usage polls, `C5`**; for
  other providers: fresh headroom if `conserve_headroom`), (4) `.matrix/risk.toml`
  trait `avoid` filter + `capability_floor`, then (5) `capacity` 60 s lease
  spreading across eligible non-Claude candidates, OR **Rust
  `ClaudeAccountGate`'s single fair per-account FIFO queue** (1 at a time,
  ≥ 60 s spaced, ≤ 6/h, unchanged concurrency cap, `C3`) when OVH `claude-code`
  is chosen. If none qualifies → `ParkedAllExhausted` with skip reasons,
  `earliestResetAtMs`, 1 `Wake` and `WatchAccounts`.
- **OVH Split placement note:** S1/S2 `AdvanceSessionAgent` runs on one runtime
  Machine (`meta.machine_id`). In Slice 5 (after Stage 4 Claude safety checks
  pass), a session already running Split on `ovh` (e.g. `codex` /
  `deepseek-harness` Split on `ovh` with a Hawk/Falcon keeper) can switch
  directly into or away from `claude-code` on `ovh` via `retain_split_binding`;
  switching a Hawk/Falcon **Colocated** session into OVH `claude-code` (or an
  exhausted OVH `claude-code` session directly to Hawk/Falcon Colocated, sending
  0 bytes to Claude under `C7`) uses Slice 5's cross-runtime-Machine handoff
  after Hub Sunset Stages 7–8. If OVH is unavailable, there is **no fallback
  route** for Claude (`C1`).
- **Carryover & first-turn token cost:** Same `session_id`, worktree, branch,
  transcript and S3 session-owned work (managed calls, background commands,
  subagents, swarms, workflows, peer watches, durable approvals, unclaimed
  queued prompts/notices, drafts). Native background tasks, unknown worker
  pins, claimed notices, permissions/elicitations, `session_delivery_hold` and
  active composer `editing` defer/block switching. Fresh switch attaches a
  deterministic XML-escaped **Turn-0 Handoff Digest** (`session_context_digest.rs`,
  ≤ 10 KiB UTF-8 ≈ 2.5–3k tokens, including compact active-work summary +
  `matrix_read` pointers), costing **~15–30k uncached tokens** on Turn 1 (vs
  150k–400k full replay). Warm switch-back reuses retired `agent_session_id`
  with an intervening-segment delta digest (~1–3k uncached tokens); cold
  switch-back rolls over automatically (`context_rollover.rs`).
- **Anti-flapping, additive marker & switch-back:** Max **3 automatic switches
  in 30 min** and **5 in 2 hours** per session (breach → `PausedHumanRequired`);
  transient circuit breaker trips at **3 consecutive failures in 10 min** (5m →
  30m cooldown); `auto_when_recovered` requires hold clear + ≥15% fresh headroom
  (or ≥5m post-expiry) + ≥1 turn and ≥5m dwell. S1's `agent_switched` marker
  (`req-sg1a09`) gains strictly optional fields (`initiator`, `ruleId`,
  `grantUsed`, `reasonCode`, `fromAgentId`, `toAgentId`, `fromLabel`, `toLabel`,
  `supervisorOpId`, `digestBytes`, `budgetAfter`), 100% rollback-safe for S1
  readers. One-click manual **Switch back** and **Pin here** always work.
- **Desktop & Phone UI (description only):** Subtle profile/pin badge on active
  Agent chip when healthy; slim Desktop fallback bar / Phone pill + bottom
  sheet showing active grants, remaining budgets, **[Switch back]**, **[Pin
  here]** and **[Turn off]**; amber `ParkedAllExhausted` banner with skip
  reasons, reset countdown and manual lower-tier options; warning banner on
  `PausedHumanRequired`; expandable `agent_switched` transcript divider. Push
  notifications fire only on park or human-required, never on routine switches.

## 10. Evidence-Ordered Roadmap, Prerequisites & Extensibility Proof

### Prerequisites against S3, S2 and Hub Sunset

- **S3 (`chg-0hf36e`) has ALREADY shipped on `main` (`b6a9099b2`):**
  `session_work`, admission locks, durable approvals, post-ACK wakeup arming
  and durable peer/wave/reminder notices (`726e208db`, `e4e0f0adc`,
  `d34c8a92a`, `8660c8a2c`) are live and ready to build on.
- **Slice 0 (missing root fixes) and Slice 1 (Pack core + `record_only` /
  `suggest`) need NONE of S2 or Hub Sunset** and ship immediately on
  `b6a9099b2`.
- **Slice 2 (`act` mode for non-Claude, non-Antigravity quota & auth switching)
  requires:** **S2 (`chg-y04py9` in-place switch + unclaimed-queue retention)**
  and **Hub Sunset Stage 1 (`matrix/ledger-volume`: Log emptying,
  `"undeliverable"`, actor-prefix routing)**. It does **NOT** wait for Hub
  Sunset Stage 7/8 thanks to the temporary Hub bridge adapter (§1.5).
- **Slice 5 (OVH `claude-code` automatic switching, Antigravity decisions &
  cross-Machine handoff)** requires **Hub Sunset Stage 4
  (`matrix/claude-safety` passing — `C10`)**, **P2/P3 (`chg-qrmhf1`)**,
  **Owner Decisions P10/P11** (for Antigravity only; Claude as an automatic
  target is already decided by the owner), and (for Hawk/Falcon Colocated ↔ OVH
  Split handoff) **Hub Sunset Stages 7–8**.

### Evidence-ordered roadmap (ranked by frequency × cost × reliable signal × safe action)

| Slice | Scope & value delivered | Depends on | Files owned | Measurement proving it helped |
| --- | --- | --- | --- | --- |
| **Slice 0 — Missing root fixes, Claude whole-account holds & `ClaudeAccountGate` (NOT Supervisor)** | (1) Populate structured exit/signal/OOM/pre-effect fields on every `Status::Crashed` (`background_jobs.rs:277`); (2) remove the Antigravity-only `named_only` filter in `reconcile.rs:68` so structured Claude high-risk signals (`NeedsAttention`/`VerificationRequired`/`Suspended`/`UnknownRefusal`/repeated refusals) and ordinary `RateLimited` + Codex 429s feed `provider_account_controls`/`QuotaHolds` with zero added Anthropic polls (`C4`/`C5`); (3) land `ClaudeAccountGate` (fair FIFO queue, 1-at-a-time ≥ 60 s spacing, ≤ 6/h cap, cached headroom check, `supervisor_claude_switch_enabled = false` gate) + all 10 fake-only `C1`–`C10` Rust tests; (4) require typed error codes on all failed managed calls and latch `needs_reauth` on first auth refusal. | None (`b6a9099b2`) | `components/server-runtime/src/server/background_jobs.rs`, `src/acp.rs`, `plugins/codex/provider.json`, `components/server-accounts/src/server/provider_accounts/controls/**`, `src/remote_runtime/native_admission.rs`, `components/server-runtime/src/server/managed_calls/**` | `"without diagnostic detail"` drops 27/mo → **0**; `"no code"` managed calls drop 6 → **0**; repeat auth storms drop 36/2 sess → **≤1/expiry**; `C1`–`C10` fake-only suite green; true Claude/Codex quota rate measured for first time |
| **Slice 1 — Pack core, capability bands, profiles & `record_only` → `suggest` mode** | Ships `session-supervisor` + `capacity` Pack core (`ProblemFact` schema, 9-tier rule table, unknown→person default, Case 1 failover, `ActorTestHarness` + rollback tests), audited `capability_bands` in `models/routing.json`, person-only Supervisor Profiles + sparse folder default + Pin, and **1-click Suggest banners** for quota/auth (all Providers, while Claude stays behind `supervisor_claude_switch_enabled = false` until Stage 4 passes) plus shadow telemetry on normal-turn-end short continues. | None (parallel with Slice 0) | `contracts/actor-sdk-v1/session-supervisor-pack/**`, `models/routing.json`, `models/scripts/score.ts`, `components/store/src/session_folders/defaults.rs`, `components/store/src/store/preferences/**`, `components/server-runtime/src/server/session_supervisor/**`, `web/src/supervisor/**` | Shadow accuracy **≥ 90%**; Suggest Accept **≥ 80%** / Dismiss **≤ 10%**; **0** Pack throws or contract breaches; baseline standstill measured per family |
| **Slice 2 — `act` mode for non-Claude, non-Antigravity quota & auth switching** | Activates live `session-supervisor` + `capacity` Packs (`workerd`), Rust 6-command gate + `NeverGrantableCeiling`, Hub bridge (`session_supervisor_hub_adapter.rs` Class 2/3 Effects + `session.sync` + `agent_api_operations` reconcile), additive `agent_switched` marker, Turn-0 active-work summary, `ParkedAllExhausted` wake, anti-flapping, `TreeBudget` escrow and `sessions.supervisor_enabled` kill switch for **Codex, DeepSeek & opted-in Matrix-Pi**. Claude stays gated until Stage 4 passes (`C10`); Antigravity stays Suggest-only (`req-zvd62w`). | Slice 0 + Slice 1 + **S2** + **Hub Sunset Stage 1** | `contracts/actor-sdk-v1/session-supervisor-pack/**`, `components/server-runtime/src/actor_runtime/**`, `components/server-runtime/src/server/session_supervisor/**`, `components/store/src/store/session_agents/advance.rs`, `src/session_context_digest.rs`, `src/config/schema.rs`, `web/src/supervisor/**`, `web/src/contextBoundaries.ts` | Median quota standstill on Codex/DeepSeek/Pi drops from minutes/hours → **< 15 s**; **0** lost/duplicated prompts; 2-min Switch-Back Undo **< 5%**; **0** Antigravity auto-actions or pre-Stage-4 Claude switches |
| **Slice 3 — Deterministic delegation care rules (Blue/Green Pack upgrade, zero Controller restart)** | Ships `owns_path_drift.ts`, `status_evidence.ts` (targeting `8 turn_not_completed`), `child_gone.ts`, `reminders.ts` (absorbing 2m/15m/30m timers) and `goal_continue.ts` (retiring Codex `_meta.cowboyGoal` across Codex/DeepSeek/Pi with completion contracts; OFF on Claude under `C9`). Each graduates `record_only` → `suggest` → `act`. | Slice 2 (+ `changedPaths`/`statusFooter` on `turn_ended`) | `contracts/actor-sdk-v1/session-supervisor-pack/rules/**` | ≥ **70%** of delegated `turn_not_completed`/missing-evidence cases resolved in 1 bounded turn; out-of-scope `owns` merges → **0**; retired legacy reminder & Codex-goal loops |
| **Slice 4 — Verified clean-crash restart, context rollover & auto-return/headroom** | Ships `clean_restart.ts` (strictly `certainty == proven_pre_effect`, max 2/10m, non-Claude `C9`), `context_health.ts` (non-Claude `C9`), and `return_policy.ts` (`auto_when_recovered` dwell/hysteresis + `conserve_headroom` + warm/cold switch-back delta). | Slice 0 (crash diagnostics) + Slice 2 | `contracts/actor-sdk-v1/session-supervisor-pack/rules/{clean_restart,context_health,return_policy}.ts`, `src/session_context_digest.rs` | Clean pre-effect crash standstill drops to **< 30 s**; **0** uncertain-effect replays; cold switch-back write spikes cut **≥ 80%** |
| **Slice 5 — OVH `claude-code` automatic switching (inbound & outbound), Antigravity decision & cross-Machine handoff / adapter removal** | **Enabled only after Hub Sunset Stage 4's Claude migration safety checks pass (`C10`):** flips `sessions.supervisor_claude_switch_enabled = true`, activating OVH `claude-code` as a normal automatic candidate for **both inbound** (fair FIFO queue, 1 at a time, ≥ 60 s spaced, ≤ 6/h, fresh `≤ 75%` 5h / `≤ 80%` 7d headroom, exact-once unsent owner prompt, `C1`–`C6`) **and dormant outbound switch-away** (0 bytes to Claude via local Rust digest, `C7`), while keeping supervisor-written `Continue`/retry prompts OFF on Claude (`C9`); applies any Owner Decisions P10/P11 for Antigravity; moves `supervisor:<id>` to direct K1 `Message` to `session:<id>` in Stages 7–8, deletes `session_supervisor_hub_adapter.rs` in Stage 11, and adds Hawk/Falcon Colocated ↔ OVH Split handoff. | Slice 2 + **Hub Sunset Stages 4 (`matrix/claude-safety`), 7–8, 11** + **P2/P3** (+ P10/P11 for Antigravity) | `contracts/actor-sdk-v1/session-supervisor-pack/rules/claude_guard.ts`, `components/server-runtime/src/server/session_supervisor/claude_safety_tests.rs`, `components/wire/src/machine_protocol/session_agents.rs`, `components/machine/src/machine_broker/session_agents.rs`, `src/remote_runtime/session_agent_advance.rs` | Fake-OVH Claude check + `C1`–`C10` suite 100% green (**0** added Anthropic usage polls, byte-identical `PassthroughBaseline`, FIFO spacing & headroom reserves upheld, **0** waves, **0** Claude→Claude rotations); **0** account warnings/suspensions |
| **Slice 6 — Plain-API Class 3 `supervisor.model_eval`, offline eval (`record_only` → `suggest` → opt-in `act`) & `superagent` retirement** | Extracts shared OpenAI-compat transport from `doc_translation/openai_compat.rs` + Rust redactor (`JudgeInputV1` ≤ 4 KiB) + strict `JudgeOutputV1` + dual per-session / K1 daily budget (`supervisor.model_eval`, `deepseek/deepseek-flash` primary + optional secondary non-Claude API); runs the 60–80 case offline benchmark (§5.5) comparing DeepSeek vs `gpt-6-luna`/alternative first; graduates `premature_stop.ts` & `compaction_lost_task.ts` (`record_only` → `suggest` → opt-in `act`); retires `server/superagent/` + `hub_superagent.rs`. | Slice 3 (+ offline benchmark pass §5.5) | `components/server-runtime/src/server/doc_translation/openai_compat.rs`, `components/server-runtime/src/server/session_supervisor/{model_eval,redact}.rs`, `contracts/actor-sdk-v1/session-supervisor-pack/rules/{premature_stop,compaction_lost_task}.ts`, `models/pilots/**`, removal of `server/superagent/**` | Offline precision **≥ 90%**, critical error **≤ 2%**, JSON validity **≥ 98%**; live p50/p90 standstill cut **≥ 50%**, Dismiss/Undo **≤ 10%**, **~1.9k** tokens/eval (< $0.05/day vs 222k legacy `superagent`) |

### Proof of extensibility: two later cases of different kinds (zero core / session-command changes)

1. **Later Case A — Deterministic Tier 7 Pack Rule: `Delegation::OwnsPathDrift`
   (`owns_path_drift.ts`):**
   - Cost: **2 Pack files + 1 test file**, deployed via **Blue/Green Pack swap
     with zero Controller restart**, graduating `record_only` → `suggest` →
     `act`.
   - Matches `ProblemFact { code: "delegation.owns_drift", certainty:
     "proven_post_turn" }`, stores its nudge count under
     `cases["owns_path_drift"]`, emits existing `Continue` once, then
     `ParkSession(human_required)` + `RecordEscalation(parent)`.
   - Zero changes to `session:<id>` commands, `capacity`, `driver.rs` or
     `scheduler.rs`.
2. **Later Case B — Model-Assisted Tier 8 Pack Rule: `Behaviour::PrematureStop`
   (`premature_stop.ts`):**
   - Cost: **2 Pack files + 1 test file**, deployed via **Blue/Green Pack swap**
     once Slice 6's shared plain-API `supervisor.model_eval` handler exists.
   - Matches `ProblemFact { code: "session.normal_turn_end", certainty:
     "heuristic" }` when Tiers 0–7 are clear and provider contracts permit
     (excluded on Antigravity under `req-9d9b13` and Claude under `C9`),
     reserves Class 3 `supervisor.model_eval` with a ≤ 4 KiB redacted
     `JudgeInputV1` + 60 s guard `Wake`, and degrades safely to no-op / tell
     person on `unknown`/`not_applied` (outage, `402`, `429`, invalid JSON or
     daily budget exhausted).
   - Zero changes to `session:<id>`, safety ceilings, Claude guards or
     anti-flapping core.

## Delta

### ADDED req-ap5w01: Supervisor runs as a per-session TypeScript Pack actor separated from Rust session facts

Optional session supervision runs as a per-session TypeScript Pack actor
(`supervisor:<session_id>`, component `session-supervisor`, lazy-created only when
Supervisor is attached) separate from the Rust `session:<id>` actor, adding zero
fields to `HubInner` and zero legacy main-Store tables. `session:<id>` owns all
session facts and exposes a small, closed 6-command Rust interface
(`SwitchAgent`, `Continue`, `CompactOrRollover`, `RestartWorker`, `ParkSession`,
`RecordEscalation`); `supervisor:<session_id>` holds only policy state, open
cases, timers, budgets and recent decisions, and never touches workers,
Machines or stores directly. All Pack code is stateless across turns inside the
shared `workerd` V8 isolate; a missing, stopped or parked Pack leaves
`session:<id>` behaving unchanged.

- Verified-by: manual:planned for Slice 1/2 — Pack statelessness lint/test, Blue/Green Pack swap without Controller restart, and degraded-Pack tests proving `session:<id>` operates identically when `session-supervisor` is stopped or parked

### ADDED req-ap5w02: Deterministic rules decide Tiers 0–7 at zero quota; Model Evaluator is a Class 3 host-paced Effect

All Tiers 0–7 decisions (safety stops, host/placement floors, human waits,
dormancy, capacity switching, clean restarts, context health, budgets and
deterministic verification) consume zero LLM tokens and operate when every
model is out of quota. Optional Tier 8 model evaluation runs solely as a
registered host Effect (`supervisor.model_eval`) with `sends_prompt() == true`,
enforced by `scheduler.rs` as Class 3 (`Unverifiable`), 1-at-a-time, 30 s
spaced, non-Claude, tool-less and capped. `not_applied`, `unknown` or timeout
outcomes settle safely without retry and never block Tiers 0–7.

- Verified-by: manual:planned for Slice 1/2/6 — zero-quota all-exhausted tests, `scheduler.rs` Class 3 / 30 s spacing tests, and `unknown`/`not_applied` safe-fallback tests

### ADDED req-ap5w03: Multi-session failover spreads across targets via a singleton capacity actor

Account holds from `quota:<account>` notify a lightweight singleton `capacity`
actor rather than fanning out to all sessions. Before issuing `SwitchAgent`,
`supervisor:<session_id>` requests a short-lived (60 s) `SwitchLease` from
`capacity` over its locally floor-filtered shortlist; `capacity` spreads
concurrent sessions across eligible non-Claude targets, enforces soft load caps,
tracks only currently-parked watchers and releases recovery wakes in staggered
batches. All Claude per-account admission (fair FIFO queue, 1-at-a-time spaced
inbound switches, headroom reserve, unchanged concurrency ceiling and
whole-account holds) is enforced separately in Rust by `ClaudeAccountGate`
(`req-ap5w08`), never delegated to `capacity`.

- Verified-by: manual:planned for Slice 1/2/5 — concurrent 16-session exhaustion simulation in `ActorTestHarness` proving even non-Claude target spread, lease expiry recovery without slot leaks, fair FIFO serialization through `ClaudeAccountGate` with zero waves, and staggered recovery wakes

### ADDED req-ap5w04: Temporary Hub adapter bridges Hub-owned sessions safely across two databases until Stage 7/8

Before `session:<id>` moves to the ledger (Stage 7 non-Claude, Stage 8 Claude),
a temporary Hub adapter posts revision-tagged events to `supervisor:<session_id>`
asynchronously without delaying dispatch, and receives outbound Supervisor
commands through K2 Effects (`supervisor.hub_command` Class 2, `supervisor.hub_continue`
Class 3) so no premature `session:<id>` actor row is created. Startup, recovery
and revision-gap resynchronization send full `session.sync` snapshots; Hub
command execution records receipts in `agent_api_operations` inside the same
main-Store transaction so K2 `reconcile()` settles lost replies without
repeating any action. The adapter is deleted in Stage 11.

- Verified-by: manual:planned for Slice 2/5 — two-database crash-injection tests killing Controller before/after Hub commit and before/after K2 settlement, plus Hub↔Actor move tests in both directions

### ADDED req-ap5w05: Revision checks, lifecycle fencing and additive Pack schemas keep open cases safe across reordering and rollbacks

Every session event and command carries `(ownerGen, sessionRev)` and a stable
`cmdOpId`. `supervisor:<id>` ignores older revisions and deduplicates repeats;
`session:<id>` rejects mismatched revisions as `stale` without burning Supervisor
budgets or anti-flap counts. Open cases survive Hub↔Actor moves cleanly, stay
on the parent across `Fork`, reset cleanly on `Clear`, pause on `Trash` and
tombstone together with `session:<id>` (including in the external deleted-actor
journal) on permanent `Delete`. Pack state uses additive `schemaVersion` with
rule-namespaced `cases[ruleId]` so Blue/Green upgrades and LKG rollbacks never
drop open cases or trigger `MAX_ATTEMPTS = 10` delivery parking.

- Verified-by: manual:planned for Slice 1/2 — out-of-order/duplicate delivery tests, stale-revision tests, Fork/Clear/Trash/Delete/Move lifecycle tests, and Pack N+1 → Pack N rollback serialization tests

### ADDED req-ap5w06: Owner grants are person-only, strictly scoped and enforced in Rust under NeverGrantableCeiling

Supervisor Profiles (`sp-<6-char>`) are person-only to create, edit or delete on
both HTTP and MCP (`owner_only_preference`, `req-a8k4mc`), defaulting to Off
globally, per folder (`DefaultKey::SupervisorProfileId`) and per session. Rust
`session:<id>` and `scheduler.rs` enforce the intersection of owner effective
policy, the 6 typed `SupervisorGrants`, parent sub-budget and compiled
`NeverGrantableCeiling` (never approving permissions, spending unlisted money,
logging in, pushing/merging/deploying/publishing, widening access/floors,
replaying uncertain effects or deleting resources). AI agents over MCP may only
read, narrow their own session or attach an owner-approved delegable profile.

- Verified-by: manual:planned for Slice 1/2 — HTTP/MCP caller-matrix tests, hostile-Pack tests proving Rust rejects forbidden commands regardless of Pack output, and live `sessions.supervisor_enabled` kill-switch tests

### ADDED req-ap5w07: Delegation keeps session_id as one stable identity with routed reports and monotonic sub-budgets

Delegated sessions may attach an optional `supervisor:<session_id>` on their
stable `session_id` (single-shot managed calls keep creation-time Routes).
Owner-only faults route directly to the Owner; task-level outcomes, budget/
failover exhaustion and unresolved `owns` drift route to `session:<parent>`
(which forwards `session.child_event` to `supervisor:<parent>` if attached),
preventing dropped reports when a parent has no Supervisor and preventing waiting
cycles. Each Supervisor supervises only its own session under a monotonic
`SupervisorBudget` (`<=` parent's remaining budget) that never resets across
switches, restarts or rollovers.

- Verified-by: manual:planned for Slice 2/3 — parent+child Supervisor isolation tests, parent-without-Supervisor escalation tests, two-channel report-routing tests and monotonic budget tests

### ADDED req-ap5w08: OVH Claude strict admission (C1–C10), Antigravity custody and safety flags are enforced in Rust

Preventing a Claude account ban ranks strictly above availability, speed and
convenience while allowing owner-listed OVH `claude-code` as an automatic
switch target (inbound and outbound) once Hub Sunset Stage 4's Claude migration
safety checks pass (`C10`). Rust (`session:<id>`, the shared per-account
`ClaudeAccountGate` in `provider_accounts/controls` + `native_admission.rs`,
and `scheduler.rs`) MUST enforce invariants `C1`–`C10` independently of any
Pack or model output: existing OVH `claude-code` path only with byte-identical
worker/launch/credentials/IPv4 egress/identity and zero fallback route if OVH
is offline (`C1`); exact-once delivery of the session's own waiting prompt +
local handover digest only when proven unsent, with zero probes, warm-ups or
uncertain resends (`C2`); one shared per-account `ClaudeAccountGate` preserving
existing concurrency limits and serializing all inbound switches through one
fair FIFO queue (1 at a time, ≥ 60 s spaced, ≤ 6/h, ≤ 20/24 h, ≥ 60 s quiet
window after restart/reset/hold-release, zero waves, `C3`); whole-account
person-only holds in `provider_account_controls` on high-risk signals
(credential rejection, repeated 401/403, verification/location, suspension/
policy notice, anomalous 429, ≥ 2 cross-session safety refusals in 1 h) while
ordinary `RateLimited` quota skips Claude (`C4`); cached collector headroom
reserve (`five_hour ≤ 75%`, `seven_day ≤ 80%`, `!stale`, ≤ 10 m old, zero extra
usage queries, `C5`); zero Claude-to-Claude account rotation (`C6`); dormant
outbound switch-away from exhausted Claude sending 0 bytes to Claude via local
Rust digest (`C7`); zero retry or cross-Provider relay of safety refusals
(`C8`); supervisor-written `Continue`, `RestartWorker`, `CompactOrRollover` and
`supervisor.model_eval` kept OFF on Claude (`C9`); and migration gate / global
kill switch / fail-closed Pack isolation (`C10`). Antigravity stays bound by
`req-zvd62w` and `req-9d9b13` unless explicitly amended by the owner, and paid
API-key Agents require explicit listing and warning chips.

- Verified-by: manual:planned for Slice 0/1/2/5 — fake-only Rust test suite (`claude_c1`..`claude_c10`) with zero live Anthropic traffic, fake-OVH `PassthroughBaseline` diff, and Antigravity `req-zvd62w`/`req-9d9b13` refusal tests

### ADDED req-ap5w09: Structured signal normalization and capability-similar selection enforce floors and fail closed

Signals across all 11 Providers, Machine host resources, `child_capacity`, S3
`session_work` and `account_controls` normalize into closed typed events.
Fallback selection filters owner-listed Agents through safety/placement/split
floors, health/holds/circuit breakers, trait `avoid` facts and versioned
Capability Bands (1–4 from `models/catalog.json` or audited
`models/routing.json`), refusing silent upgrades into gated tiers. When no
candidate qualifies, Supervisor parks in `ParkedAllExhausted` with per-candidate
skip reasons, `earliestResetAtMs`, 1 `Wake` and `WatchAccounts`.

- Verified-by: manual:planned for Slice 1/2 — recorded 11-Provider fixture matrix, `select_fallback` property tests and `score.ts --audit` band checks

### ADDED req-ap5w10: Dormant at-most-once execution, anti-flapping, additive markers and switch-back keep sessions predictable

`SwitchAgent`, `CompactOrRollover` and `RestartWorker` execute only when
dormant/safe, preserving S3 work, unclaimed queued prompts/notices, durable
approvals and drafts, attaching a ≤ 10 KiB Turn-0 digest (or warm delta / cold
rollover on switch-back) via `Carrier` CAS, and recovering idempotently across
crash points CP1–CP10. Per-session switches cap at 3/30m and 5/2h; transient
circuit breakers trip at 3 failures/10m; `auto_when_recovered` enforces dwell
and hysteresis; additive `agent_switched` fields remain S1-rollback-safe;
one-click manual Switch Back and Pin always work.

- Verified-by: manual:planned for Slice 2/4 — CP1–CP10 crash-injection tests, randomized anti-flap fuzzing, S1-reader compatibility tests and manual Switch Back tests

### ADDED req-ap5w11: Supervisor consolidates partial supervisors, composes with multi-vendor Swarm and exposes clear UI

Supervisor calls `QuotaHolds`, ledger `Wake`, S2 `AdvanceSessionAgent`,
`context_rollover`, S3 `peer_watches`/`peer_notices` and Rust crash fences,
leaves `automations`/`workflows`/`EXECUTOR_CONTRACT_V4` intact, absorbs
Codex-only `delegation_goal`, `superagent` and 2m/15m/30m reminder timers as
Pack rules, and composes cleanly with future multi-vendor `swarm:<id>`. Desktop
and mobile UI expose Supervisor grants, budgets, fallback controls, skip reasons
and expandable audit markers, pushing alerts only on park or human-required.

- Verified-by: manual:planned for Slice 1/2/3/6 — UI component tests, retirement checks removing absorbed loops, and multi-vendor Swarm composition tests

### ADDED req-ap5w12: Two-layer supervision tree bounds depth, tree-wide budgets, shared-cause storms and orphans

Always-on process supervision stays in Rust Core while optional task
supervision forms a tree rooted at the Owner along existing authoritative
delegation links (resolved through `req-6d2x7r` Replace continuations, never
following mutable sidebar presentation links or interactive forks). Default
strategy is `one_for_one` with no automatic sibling restarts. Supervision depth
is capped at `0..=3`, child budgets are escrowed out of parent allowances so
`sum(spent + reserved) <= Root Budget` across the tree (preventing multi-level
retry amplification), and shared-cause account/Machine outages coalesce via
`capacity` and `sharedCauseKey` to at most one Owner alert per cause epoch.
Parent S2 switches, quota parks, stops and clears keep active children running;
orphaned worktree sessions freeze autonomous continuation and adopt to Owner.

- Verified-by: manual:planned for Slice 2/3 — depth-3 anti-amplification tests, tree-budget escrow & remainder-return tests, 8-branch shared-cause coalescing tests, parent-lifecycle & orphan freeze-and-adopt tests, and sidebar-detach invariance tests

### ADDED req-ap5w13: Rules require typed ProblemFacts, default unknown types to the person, and graduate through three measured stages

Every Supervisor rule matches a bounded, typed `ProblemFact` (`code`, `family`,
`certainty`, `evidence`, `ownerGen`, `sessionRev`) and must satisfy all five
admission gates (reliable signal, safe when wrong, at-most-once safe on repeat,
policy knowledge outside Core, and not a bug requiring a root fix). Unmatched
`ProblemFact.code` values default to telling the person (`RecordEscalation`)
with zero mutation. Every new Pack rule graduates sequentially through
`record_only` (≥ 14 d or 30 events, 0 throws/breaches, ≥ 90% accuracy) →
`suggest` (≥ 14 d and 20 responses, ≥ 80% accept, ≤ 10% dismiss) → `act`
(continuous monitoring with automatic demotion on > 10% 2-min undo or any
uncertain-effect breach).

- Verified-by: manual:planned for Slice 1/2 — unknown-code escalation tests, three-stage mode enforcement tests proving `record_only` and `suggest` emit zero mutating commands, and graduation metric queries in `evals.sqlite`

### ADDED req-ap5w14: Plain-API judgement calls use redacted structured payloads, bounded budgets, advice-only outputs and an offline quality gate

When Tier 8 invokes `supervisor.model_eval`, Rust MUST dispatch a stateless
plain-HTTPS OpenAI-compatible JSON request (reusing the `doc_translation`
OpenAI-compat transport, zero agent worker subprocess, non-Claude only,
primary `deepseek/deepseek-flash` with optional secondary non-Claude vendor),
enforcing: redacted structured `JudgeInputV1` ≤ 4 KiB (never raw transcripts,
files, diffs, command output or secrets; per-folder `no_prc_api` opt-out),
strict `JudgeOutputV1` schema validation (`max_tokens: 256`), 15 s HTTP / 25 s
wall timeout (≤ 1 pre-body retry on `503`/`504`, 0 retries on `401`/`402`/
`429`/schema error, 0 K2 retries after `MayHaveSent`), dual per-session and
K1/K2 `daily_budget_cap_minor` budgets, and credential sourcing strictly from
Service env (`COWBOY_SUPERVISOR_JUDGE_API_KEY`) or an explicitly owner-selected
Service `deepseek-api-key-v1` vault (never reading Machine credential files).
Outputs are advice only (Rust Core enforces every action), any missing/late/
invalid reply degrades safely to fixed rules or telling the person, and no
judge may advance past `record_only` without passing the stratified offline
benchmark (precision ≥ 90%, critical decision-wait error ≤ 2%, schema validity
≥ 98%).

- Verified-by: manual:planned for Slice 6 — fake-HTTP judge failure tests (401/402/429/503/504/timeout/empty-JSON/daily-budget-exhausted), redactor secret-stripping tests, no-Machine-credential-read static test, and stratified 60–80 case offline benchmark report

## Verification

### Planned stage 2 verification suite

1. **TypeScript Pack suite (`bun test contracts/actor-sdk-v1/session-supervisor-pack/`):**
   all 33 catalogue decision paths, 9-tier precedence conflicts, Pack
   statelessness check, Pack N+1 → Pack N rollback serialization compatibility,
   16-session `capacity` spreading & lease expiry, out-of-order/duplicate/stale
   revisions, Fork/Clear/Trash/Delete/Move transitions, and zero-quota parking.
2. **Hostile-Pack & Rust safety-gate tests:** craft a mock Pack proposing
   unlisted targets, non-OVH Claude routes, stale/low-headroom Claude targets,
   Claude-to-Claude rotation, Supervisor-written prompts/retries on Claude
   (`C1`–`C10`), permission approvals, mid-turn switches, uncertain-effect
   replays and Class 1 prompt effects; assert Rust `session:<id>`,
   `ClaudeAccountGate` and `scheduler.rs` refuse every single one.
3. **CP1–CP10 & two-database Hub-adapter crash tests:** kill/restart Controller
   at every crash point in §1.8 (both Hub-adapter mode and post-Stage 7 actor
   mode) with active S3 work, queued prompts, notices and drafts; assert zero
   dropped/duplicated prompts or notices, single `agent_switched` marker and
   idempotent `reconcile()` via `agent_api_operations`.
4. **Supervisor-tree tests:** depth-3 anti-amplification (verifying parent
   Supervisor never retries an exhausted child fault), `TreeBudget` escrow and
   unused-remainder return, 8-branch shared-cause account exhaustion coalescing
   to 1 Owner push + staggered wakeups, parent Switch/Park/Replace/Stop/Clear/
   Trash/Delete child behaviour, orphan worktree freeze-and-adopt to Owner, and
   sidebar-detach invariance (`src/core/session_parent.rs`).
5. **Claude `C1`–`C10` fake-only suite, plain-API judge tests, Provider fixtures & UI/audit checks:**
   all ten Rust fake-only Claude tests (`claude_c1`..`claude_c10` in §4.4,
   zero live Anthropic traffic, verifying byte-identical fake-OVH
   `PassthroughBaseline`, exact-once unsent prompt delivery, fair FIFO queue +
   ≥ 60 s spacing + ≤ 6/h cap + zero waves, whole-account person-only holds,
   `≤ 75%` 5h / `≤ 80%` 7d fresh headroom with 0 extra polls, zero
   Claude→Claude rotation, zero-byte outbound switch-away, zero Supervisor-written
   Claude prompts and Stage 4 migration gate), fake-HTTP `supervisor.model_eval`
   failure/redaction/budget tests (401/402/429/503/504, empty/malformed JSON,
   `DailyBudgetExceeded`, `no_prc_api` opt-out) and stratified offline
   benchmark (§5.5), recorded 11-Provider fixtures, `score.ts --audit`,
   Desktop/Phone UI tests and `just check-compact`.

- Verified-by: check:docs-index-check
- Verified-by: manual:stage 1 research & specification verified with `vasco spec check --base=origin/main --strict` (zero errors, zero new warnings), `vasco spec check-diff origin/main..HEAD` and `just docs-index-check`

## Open Questions

### Technical questions for the second model

1. **T1 — Hosting `capacity` in `quota-hold` vs its own Pack component:**
   Should the singleton `capacity` actor live inside the existing `quota-hold`
   Pack component (same `workerd` process as `quota:<account>`, zero extra
   memory slot, direct cross-actor message routing) or in its own `capacity`
   component (or inside `session-supervisor`)?
   *Recommendation:* Host `capacity` inside the **`quota-hold` component** so
   account holds and capacity leases deploy and version together with zero
   extra `workerd` process.
2. **T2 — Actor-prefix → component routing in Stage 1 (`delivery.rs:152-158`):**
   Currently `due_deliveries` assigns a newly messaged actor the *sender's*
   component (`sc.component`). Should Hub Sunset Stage 1 add a static
   prefix-to-component map in `ActorRuntimeHost` (`supervisor:*` → `session-supervisor`,
   `quota:*` / `capacity` → `quota-hold`, `session:*` → `session`) alongside
   explicit `supervisor.attach` creation?
   *Recommendation:* **Yes** — eliminates cross-component misbinding bugs
   permanently for all Packs (`swarm:*`, `workflow:*`, `supervisor:*`, `capacity`).
3. **T3 — Pre-Stage 7 Hub bridge Effects (`supervisor.hub_command` / `supervisor.hub_continue`):**
   Using Class 2 (`Authoritative` + `reconcile()` against `agent_api_operations`)
   for control commands and Class 3 (`Unverifiable`, 30 s spaced) for `Continue`
   avoids creating premature `session:<id>` actor rows before Stage 7. Any edge
   case where Hub-side `SwitchAgent` needs Class 3 instead of Class 2?
   *Recommendation:* Keep `SwitchAgent` **Class 2**, because S1
   `AdvanceSessionAgent(op_id)` is already idempotent and reconcilable by
   `session_agent_advances` + `agent_api_operations`; keep `Continue` strictly
   **Class 3**.
4. **T4 — Same-account Antigravity quota-group switch (`claude_gpt` ↔ `gemini`):**
   Go through S2 `AdvanceSessionAgent` or a lighter in-agent model switch?
   *Recommendation:* Unify on S2 `AdvanceSessionAgent` for uniform
   `session_agents`, telemetry attribution and markers.
5. **T5 — Relaxing S1's `queue.is_empty()` check in S2:**
   Freeze queue drain/edits under the advance reservation while keeping
   unclaimed queued prompts and unclaimed S3 notices in place (refusing only
   `dispatch_pending`, `in_flight` or claimed notice attempts)?
   *Recommendation:* **Yes** — required for pre-dispatch failover.
6. **T6 — Post-`MayHaveSent` 429 on non-Claude Providers:**
   Auto-forward only pre-dispatch holds and signed `not_dispatched` receipts,
   requiring 1-tap confirmation on every post-`MayHaveSent` 429?
   *Recommendation:* **Yes** — keeps at-most-once free of adapter gray zones.
7. **T7 — `supervisor:<id>` deletion on permanent purge:**
   Should `library` add `supervisor:<id>` directly to the terminal deletion list
   beside `session:<id>` (including in the external deleted-actor journal), or
   let `supervisor:<id>` self-retire on `"undeliverable"`?
   *Recommendation:* **Both** — `library` tombstones `supervisor:<id>` with
   `session:<id>` so restore cannot resurrect it (`req-hs7a09`), and
   `"undeliverable"` handles any race cleanly.
8. **T8 — `owns` path-drift check frequency (Slice 3):**
   Check `git diff --name-only <base>..HEAD` + `git status --porcelain` on
   every `TurnEnd` (fast local metadata read) or only on terminal `STATUS:`?
   *Recommendation:* Every `TurnEnd` so out-of-scope edits are caught on turn 1.
9. **T9 — `TreeBudget` escrow remainder return vs static carve-out:**
   When a delegated child finishes having spent only 2 of its 8 escrowed turns
   (or 0 of its 2 switches), should `session.child_event(unusedBudget)` refund
   the unused remainder to its parent's remaining budget, or keep static
   carve-outs?
   *Recommendation:* **Refund unused remainder on child completion** (strictly
   bounded by `escrowed - spent`, idempotent per `childSessionId`), so parents
   running sequential waves do not starve from conservative estimates while
   `sum(spent + reserved) <= Root Budget` still holds at every instant.
10. **T10 — Slice 0 structured crash diagnostics (`background_jobs.rs:277`):**
    What minimal closed fields on `Status::Crashed` guarantee `certainty ==
    proven_pre_effect` vs `uncertain_effect` so Slice 4 clean-crash restart is
    provably safe?
    *Recommendation:* Require `{ exit_code?, signal?, cgroup_oom: bool,
    had_in_flight_prompt: bool, had_may_have_sent: bool }` populated at the
    worker/Machine boundary; any missing record defaults to `uncertain_effect`.
11. **T11 — `ClaudeAccountGate` FIFO queue, pacing & stale-usage defaults (`C3`, `C4`, `C5`):**
    Are the proposed `[ASSUMPTION]` defaults — **≥ 60 s** inbound spacing
    (1 at a time), **max 6/rolling 60 m** and **20/24 h**, **≥ 60 s** quiet
    window after restart/reset/hold-release, **10 min** collector freshness TTL
    (2× the 5-min poll interval), and anomalous-429 detection at **`< 50%`**
    fresh cached usage — well-bounded for `ClaudeAccountGate`'s fair per-account
    FIFO queue, and should FIFO entries expire cleanly if a waiting session
    gets served by another non-Claude candidate first?
    *Recommendation:* **Yes** — expire/withdraw FIFO entries immediately when
    the session switches elsewhere, cancels or turns Supervisor off, so the FIFO
    queue never holds dead slots or wastes an hourly token.
12. **T12 — Shared OpenAI-compat transport & `supervisor.model_eval` K2 retry boundary (§5.4 / §5.7):**
    Should `supervisor.model_eval` keep `EffectClass::Unverifiable` (`sends_prompt()
    == true`, 30 s spaced, zero K2 retries after `MayHaveSent`) while allowing
    at most 1 pre-body HTTP retry on `503`/`504` inside the 25 s dispatch wall
    cap, and extract a shared `openai_compat` HTTP helper from
    `components/server-runtime/src/server/doc_translation/openai_compat.rs`?
    *Recommendation:* **Yes** — preserves K2's Class 3 anti-storm/budget
    invariants while absorbing single-request DeepSeek 503 blips cleanly and
    avoiding a duplicate HTTP client.

### Product choices for the owner

*(Product name decided by owner: **Supervisor**, component `session-supervisor`,
actor `supervisor:<session_id>`, no aliases; **process supervisor** for
`src/supervisor.rs`.)*

1. **P2 — Default state:** **Off by default** until assigned at owner, folder
   or session level, or auto-enable a default non-Claude profile?
   *Recommendation:* **Off by default**.
2. **P3 — Delegation identity:** Confirm **(a)** (`session_id` as one stable
   identity with optional `supervisor:<session_id>`, escalating host/worktree
   replacement to `session:<parent>`) rather than a separate top-level Goal
   Supervisor entity?
   *Recommendation:* **(a)**.
3. **P4 — Claude admission tuning & `matrix-pi-anthropic` (`C3`, `C5`, `C9`):**
   *(Already decided by owner: OVH `claude-code` IS an automatic switch target
   once Stage 4 migration safety checks pass.)* Confirm: (a) the proposed
   `[ASSUMPTION]` headroom reserve (**25% 5-hour / 20% weekly** kept free for
   owner-started work) and inbound pacing (**1 at a time, ≥ 60 s spacing, max
   6/hour, 60 s post-reset/restart quiet window**); and (b) keep commercial
   API-key `matrix-pi-anthropic` outside automatic Claude switching for now (or
   admit it separately under the same OVH + `ClaudeAccountGate` rules with a
   paid-API warning chip)?
   *Recommendation:* **(a) Accept 25% 5h / 20% weekly reserve and 60 s / 6/h
   pacing** (owner-tunable in `src/config.rs`); **(b) start Slice 5 with OVH
   `claude-code` only** per Rule 1.
4. **P5 — Paid API keys:** Require explicit warning chip and default
   `allow_for_delegated_children: false` when adding `billing == "api"` Agents?
   *Recommendation:* **Yes**.
5. **P6 — Default `capability_floor` and `return_policy`:** Default to
   **`same_tier`** and **`manual`** return?
   *Recommendation:* **Yes** (protects quality and warm prompt caches).
6. **P7 — Tier 8 Model Evaluator backend & default mode (Slice 6, Section 5):**
   Approve plain-API **`deepseek/deepseek-flash`** (with optional secondary
   non-Claude plain-API vendor such as `openai/gpt-6-luna` for outages /
   `no_prc_api` folders) backed by a dedicated Service API key
   (`COWBOY_SUPERVISOR_JUDGE_API_KEY`, default **$0.50/day** cap), gated behind
   the 60–80 case offline benchmark and defaulting to **`record_only` /
   `suggest`** with `coordinate` opt-in only?
   *Recommendation:* **Yes** (dedicated key isolates the ~$0.75/mo judge wallet
   from coding fallback spend; zero model calls in Slices 0–5).
7. **P8 — First Slice 3 Pack rule after quota switching:** Clean-crash restart
   (waits for Slice 0 crash diagnostics), context rollover, cross-Provider goal
   continuation, or `owns`/evidence verification?
   *Recommendation:* **`owns`/evidence verification + cross-Provider goal
   continuation** first in Slice 3, then verified clean-crash restart in Slice 4.
8. **P9 — Opt-in fail-fast wave pause (`one_for_all` for delegated waves):**
   Should tightly coupled delegated waves expose an opt-in
   `pause_siblings_on_terminal_failure` flag (pausing new turns on remaining
   wave siblings without deleting worktrees when one critical task blocks), or
   leave all sibling waves `one_for_one` until Swarm/Workflow DAGs land?
   *Recommendation:* Keep **`one_for_one` only in Slices 1–2**, and expose
   opt-in fail-fast wave pause in `swarm:<id>` / `workflow:<id>` (and S3 wave
   notices) once multi-vendor Swarm lands.
9. **P10 — Antigravity switching scope (`req-zvd62w` amendment decision):**
   `req-zvd62w` currently forbids automatic quota-driven switching and
   alternative-account fallback on Antigravity. Choose: (a) keep Antigravity
   Suggest-only permanently, (b) amend `req-zvd62w` to allow switching *away*
   from exhausted Antigravity to another Provider (Codex/DeepSeek), or (c)
   also allow one explicitly owner-listed Antigravity account as a cross-Provider
   target (still forbidding Antigravity-to-Antigravity account rotation)?
   *Recommendation:* Start with **(a) Suggest-only** in Slices 1–4, then
   consider **(b)** (switching *away* from exhausted Antigravity to Codex /
   DeepSeek, which reduces Antigravity load) in Slice 5.
10. **P11 — Antigravity continuation scope (`req-9d9b13` amendment decision):**
    `req-9d9b13` forbids unattended automation and automatic continuation loops
    on Antigravity (even though 67 of the 118 short "continue" follow-ups in
    the 45-day data were on Antigravity). Keep Antigravity Suggest-only /
    Escalate-only for continuation, or amend `req-9d9b13` for explicitly
    bounded goal contracts?
    *Recommendation:* Keep **Suggest-only** on Antigravity (zero automatic
    continuation loops) unless shadow data in Slice 1/6 justifies a narrowly
    scoped owner amendment to `req-9d9b13`.
11. **P12 — DeepSeek data residency & Role B coding fallback policy (§5.1 / §5.6):**
    (a) Is sending ≤ 4 KiB redacted `JudgeInputV1` (no source files, diffs,
    stdout or secrets) to DeepSeek's PRC-hosted API (no official ZDR)
    acceptable for personal/solo repos while excluding sensitive/client repos
    via folder `no_prc_api`? *Rec:* **Yes** (with `no_prc_api` opt-out +
    optional non-PRC secondary route). (b) For **Role B** (last-fallback coding
    work via `deepseek-harness` / `matrix-pi-deepseek`), keep it **explicit
    owner-listed opt-in only** (never silently substituted for Band 4 flagship
    models under `same_tier` until `models/` scores DeepSeek V4.1 Flash)?
    *Rec:* **Yes**.
