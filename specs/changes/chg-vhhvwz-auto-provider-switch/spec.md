# General optional session supervisor (Session Steward) and automatic provider switching

## Context

Matrix sessions run long-lived coding and delegation tasks across multiple
Providers, Accounts, Machines and worktrees. Today, failure handling and
follow-through are split across eleven overlapping mechanisms (`goal mode`,
`superagent`, `peer_watches`/reminders, `account_controls`, `crashed_drain`,
`context_rollover`, `hub_wakeup`, `automations`, `Swarm`, `workflows` and
manual owner action), while hitting a quota limit still parks the session queue
(`chg-dn35k8` Decision 19) and forces creating a new session.

This specification designs a **general, optional session supervisor** — named
**Session Steward** (`steward:<session_id>`) so it never clashes with Matrix's
process **Supervisor** (`src/supervisor.rs`, `docs/architecture/03-supervisor.md`)
or legacy **Super-agent** (`src/core/hub_superagent.rs`) — centered directly on
Matrix's **Actor ABI v1** (`chg-zvd8v2`) and **Hub Sunset** (`chg-n24pzc` on
`origin/matrix/hub-sunset-plan`), with **automatic Provider switching** as its
first shipped case.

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
     (`req-sg1a09`) on one `meta.machine_id`; S3 (`chg-0hf36e`: `session_work`,
     durable approvals/notices) and S2 (`chg-y04py9`: in-place switch, Turn-0
     digest, relaxing `queue.is_empty()`) are specified, not built.
   - Official Claude (`claude-code`, `matrix-pi-anthropic`) stays pinned to OVH
     (`NoInet6Sockets`, `StaticIpv4`, `NativePassthrough`, `NativeOwned`,
     Guard A AND Guard B, `req-v2f001`, `req-v2a102`, `req-ev1a05`, `req-hs7a06`).
   - Real incidents and constraints come from `docs/uncertain-effect-recovery.md`
     (F1–F7), `docs/architecture/runtime-incident-ledger.md`,
     `docs/superagent-usage-patterns-2026-11.md` (12-session audit & 2026-11-07
     pilot), `docs/sessions-delegate.md`, `child_capacity.rs` (8 active / 32
     total) and `host_resources.rs` (disk watermark & cgroup memory headroom).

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
- **Vendor error contracts**
  ([Anthropic Errors](https://platform.claude.com/docs/en/api/errors),
  [Anthropic Rate Limits](https://platform.claude.com/docs/en/api/rate-limits),
  [OpenAI Errors](https://platform.openai.com/docs/guides/error-codes),
  [OpenAI Rate Limits](https://platform.openai.com/docs/guides/rate-limits),
  [Google Cloud Errors](https://cloud.google.com/apis/design/errors),
  [Gemini Troubleshooting](https://ai.google.dev/gemini-api/docs/troubleshooting)):
  separate quota/rate limits (`429`), overload (`529`/`503`), spend (`402`),
  auth (`401`/`403`) and context limits (`400`).

## Options & Trade-offs

### 1. Separate TypeScript Pack actor (`steward:<session_id>`) vs rules inside Rust `session:<id>`

**Strongest argument FOR putting Steward rules inside Rust `session:<id>`:**
- *Zero eventual-consistency gap:* `session:<id>` owns queue, in-flight prompt,
  dormancy, work leases and revision in one K1 SQLite transaction. In-session
  rules see exact state with zero message hops, zero stale-revision retries,
  zero dual-actor move/delete coordination and sub-millisecond pre-dispatch
  decisions.
- *Simpler Hub transition and fewer moving parts:* Just like `chg-n24pzc`
  Stage 2 extracts `session-rules` in Rust (called synchronously by Hub first,
  then `session:<id>`), Rust Steward rules would need no two-database sync, no
  `workerd` Pack slot and no Rust↔TS schema drift.

**Why separate TypeScript Pack (`steward:<session_id>`) + Rust safety gate in
`session:<id>` WINS:**
1. **Hot-deployable policy without Controller restarts (decisive):** Steward is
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
   `steward:<session_id>` guarantees that a buggy, slow, parked or stopped
   Steward Pack leaves `session:<id>` behaving identically to today.
3. **Clean separation of policy vs hard invariants:** `session:<id>` (Rust) and
   `scheduler.rs` (Rust) still enforce **100% of safety invariants** (authority,
   `NeverGrantableCeiling`, dormancy, uncertain-effect fence, `PlacementFloor`,
   Claude Guard A+B, Class 3 prompt spacing). Policy agility lives in TS;
   non-negotiable safety stays compiled in Rust.
4. **Latency is negligible at turn boundaries:** 2–13 ms across two actors once
   per turn end or quota exhaustion is invisible beside 5–60 s LLM turns.

### 2. One actor per supervised session vs one Pack actor for all sessions (~1,200 sessions)

| Dimension | Option A: One `steward:<session_id>` per supervised session (**Chosen**) | Option B: One shared `steward:all` actor for all 1,200 sessions (**Rejected**) |
| --- | --- | --- |
| **Idle cost (1,200 sessions, ~3–16 active)** | Lazy-created only when Steward is attached. Even if all 1,200 attached: ~1–2 KiB/row ≈ **2.4 MiB** in `actors` (Log emptied after 72 h), **0 B V8 RAM**, **0 CPU**, **0 wakes** for idle sessions | Single state blob = ~1–2.4 MiB → **exceeds `workerd_executor.rs` `max_response_bytes = 1 MiB`!** Every single turn parses & rewrites all 1,200 sessions |
| **Concurrency & throughput** | `driver.rs` batches up to `BATCH = 16` actors concurrently (p50 2 ms / p99 13 ms per turn); zero cross-session CAS contention | `due_deliveries` (`delivery.rs:157`) delivers **at most 1 entry per actor per batch** → serializes the whole host single-file with constant `"stale revision"` retries |
| **Fault isolation** | One malformed session parks only its own delivery (`MAX_ATTEMPTS = 10`) | One bad session or growing map risks stalling or breaking all 1,200 sessions |
| **Lifecycle & deletion** | 1:1 with `session:<id>` trash/delete/restore tombstones and Log audit trail | Must hand-implement deletion/restore pruning inside one giant JSON blob |

**Companion singleton:** Pair per-session `steward:<session_id>` actors with
one tiny **`capacity`** Pack actor (~5–20 KiB total: active account/group
holds, short-lived 60 s switch leases, and only *currently parked* session IDs)
to coordinate multi-session spreading without ever holding all 1,200 sessions.

### 3. Product naming

- **Chosen:** **Session Steward** (UI: **Steward**, **Steward Profile**; Pack
  component: `session-steward`; actor ID: `steward:<session_id>`). Plain
  English, conveys bounded caretaker authority, avoids clashing with process
  **Supervisor** (`src/supervisor.rs`) and legacy **Super-agent**
  (`src/core/hub_superagent.rs`).
- **Best alternative:** **Care Policy** / **Session Warden** (Owner Question P1).

### 4. Delegation identity: (a) vs (b) vs (c)

Evaluated in full in **Section 2** and **Section 4**. **Chosen:** **(a)
`session_id` as the single stable identity** with an optional
`steward:<session_id>`, plus Parent re-delegation for cross-Machine/wedged-worktree
recovery.

## Core Invariants (Fixed Rules)

1. **Claude account protection.** Official Claude (`claude-code`,
   `matrix-pi-anthropic`) stays pinned to OVH (`NoInet6Sockets`, `StaticIpv4`,
   `NativePassthrough`, `NativeOwned`, Guard A AND Guard B, `req-hs7a06`).
   Steward adds **zero** background polls, probes or keepalives to Anthropic,
   never raises per-account concurrency or emits prompt bursts (at most 1
   concurrent auto-switch onto Claude via `capacity` lease), never replays an
   uncertain Claude turn, holds Claude rate limits account-wide, never chooses
   Claude as an automatic target unless explicitly listed by the owner, and
   never uses Claude as a Model Evaluator.
2. **At-most-once delivery and dormancy.** `session:<id>` (Rust) rejects
   `SwitchAgent`, `CompactOrRollover` and `RestartWorker` unless dormant/safe
   (no running turn, tool permission, elicitation, claimed notice attempt,
   native background task, unknown worker pin, `MayHaveSent`/`AbandonedUnknown`
   or `session_delivery_hold`). No prompt or notice is ever lost or duplicated.
3. **No loops, no flapping, full owner control.** Bounded intensity caps
   (`3/30m`, `5/2h`), circuit breakers, return hysteresis and monotonic budgets
   prevent loops. Every action appends a clear transcript marker. The owner can
   disable Steward globally, per folder or per session, pin and switch back.
4. **Zero-quota resilience.** Tiers 0–7 and all core switching, spreading,
   parking and wake decisions use zero LLM tokens and zero Provider RPCs.
5. **No new legacy Hub state.** Durable Steward state lives solely in
   `home.sqlite3` actors (`steward:<session_id>`, `capacity`, `quota:<account>`).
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
        ST["steward:session_id\nComponent: session-steward\nPolicy, open cases, timers, budgets"]
        CAP["capacity (singleton)\nComponent: quota-hold (or capacity)\n60s switch leases & staggered wakes"]
        QA["quota:account\nComponent: quota-hold\nPer-group holds & resets"]
    end

    S -- "lifecycle / refusal / cmd_result\n(K1 Message w/ ownerGen+sessionRev)" --> ST
    ST -- "6 closed commands\n(K1 Message w/ cmdOpId+expectedRev)" --> S
    ST <-- "ReserveSwitchTarget / TargetReserved\nConfirm / Release / WatchAccounts" --> CAP
    QA -- "account_held / account_cleared\n(1 message to capacity, never 1200)" --> CAP
    ST -- "steward.model_eval (Class 3)\n(and pre-Stage 7 Hub bridge Effects)" --> SCHED
    SCHED -- "matrix.effect\n(applied / not_applied / unknown)" --> ST
    S -- "RecordEscalation(parent) → peer_notice" --> P
    ST -. "durable Wake (matrix.wake)" .-> DRV
    DRV -. "due wake / message / effect" .-> ST
```

| Actor / Component | Runs as | Owns | Never touches |
| --- | --- | --- | --- |
| `session:<id>` | Rust actor (`session` slot; Hub before Stage 7/8) | Authoritative session facts, queue, dormancy, work leases, agent segments, closed 6-command gate, Rust safety/authority/floor checks | Policy rule authoring, multi-session spreading, diagnostic LLM evals |
| `steward:<session_id>` | TypeScript Pack (`session-steward` component, lazy per opted-in session) | Chosen profile ref & version, cached session mirror `(ownerGen, sessionRev)`, open cases, switch/attempt history, active wakes, monotonic budgets, last decisions | Workers, Machines, SQLite/Store directly, credentials, other sessions directly |
| `capacity` | TypeScript Pack singleton (hosted in `quota-hold` or `capacity` component) | Account/group hold index, active 60 s switch leases, soft concurrency ceilings (Claude = 1), currently-parked watch list, staggered wake release | Session transcripts, prompts, all 1,200 idle sessions |
| `quota:<account>` | TypeScript Pack (`quota-hold` component, already live) | Per-account / per-group `QuotaHolds` & reset deadlines (`req-a8k4mg`) | Session subscriber lists (notifies `capacity` only) |
| `scheduler.rs` | Rust K2 host | Class 3 `steward.model_eval` (1 at a time, 30 s spacing, non-Claude, tool-less) and temporary pre-Stage 7 Hub bridge handlers | Policy rules |

### 1.2 Audit of the planner's 8 points against real code (and corrections)

Checking every point of the planner's proposal against `driver.rs`,
`scheduler.rs`, `turn.rs`, `delivery.rs`, `ledger.rs`, `quota_actor.rs`,
`chg-zvd8v2` and `chg-n24pzc` validates the core design and catches **six
concrete codebase realities** that must be handled explicitly:

1. **Cross-component first message bug (`delivery.rs:152-158`):** When an actor
   emits a `Message` to a recipient that does not yet exist in `actors`,
   `due_deliveries` currently falls back to `sc.component` (the **sender's**
   component!). If `session:<id>` (Rust `"session"`) sent the first message to
   an uncreated `steward:<id>`, `steward:<id>` would permanently bind to
   `"session"` instead of `"session-steward"`.
   *Fix:* (a) Create `steward:<id>` explicitly via a `steward.attach` turn on
   component `"session-steward"` when Steward is enabled (keeping unopted
   sessions at zero actor rows), AND (b) add actor-prefix → component routing
   (`steward:*` → `session-steward`, `quota:*` / `capacity` → `quota-hold`,
   `session:*` → `session`) in Hub Sunset Stage 1.
2. **`recipient deleted` aborts sender commit today (`ledger.rs:413-421`):**
   Today, emitting a message to a tombstoned actor aborts the sender's entire
   K1 transaction. Inter-actor `session:<id>` ↔ `steward:<id>` messaging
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
   *currently parked* Stewards and wakes them in staggered batches.
5. **Parent reports go to `session:<parent>`, not directly to
   `steward:<parent>`:** Because a parent's Steward is optional (and its Pack
   may be stopped), child escalations ALWAYS target `session:<parent>` (Rust,
   always present, owns S3 `peer_notices`), which records the durable fact and
   forwards `session.child_event` to `steward:<parent>` if attached.
6. **Pre-Stage 7 Hub sessions cannot receive ledger `Messages` directly:** If
   `steward:<id>` sent a K1 `Message` to `session:<id>` before Stage 7,
   `driver.rs` would instantiate a row in `actors` under `session:<id>` and
   collide with Stage 7's session import! Before Stage 7 (and Stage 8 for
   Claude), Steward dispatches commands to Hub-owned sessions through K2
   **Hub bridge Effects** (`steward.hub_command` Class 2 + `steward.hub_continue`
   Class 3), switching to direct K1 `Message` to `session:<id>` once the
   session moves to an actor (details in §1.5).

### 1.3 Shared V8 isolate and cost at 1,200 sessions

- **One shared `workerd` process per Pack component (`live.rs:55-68`):**
  Component `session-steward` runs one `workerd` process (`memoryMb = 64..128`,
  `--multithreaded`, `globalOutbound = "none"`), plus a temporary second
  candidate process during Blue/Green swaps.
- **Zero per-session isolate or RAM residency:** Every turn posts
  `{now_ms, snapshot, op_id, input}` over loopback HTTP and returns a JSON
  proposal. Between turns, an idle `steward:<session_id>` uses **0 bytes of V8
  memory** and **0 CPU**.
- **Stateless JS invariant:** Because all `steward:<session_id>` actors share
  one V8 isolate (potentially across multiple owners), the Pack MUST keep zero
  mutable state in module globals; every decision derives strictly from
  `snapshot.state`, `input`, and `now_ms` (audited by Pack lint/tests).
- **Scale math (1,200 sessions, 3 p50 / 16 max active):**
  - SQLite `actors` size (worst case, all 1,200 attached): ~2.4 MiB (~2 KiB per
    actor; bounded to ≤ 16 KiB hard limit per actor, old Log states emptied
    after 72 h per Stage 1).
  - Event rate: Hawk measures 2,386 turns / 7 days (≤ 7 dispatches/min). Even
    with 3–5 Steward turns per active session minute, total host load is < 1
    turn/s against `workerd`'s ~100–500 turns/s capacity.
  - `capacity` singleton state: ~5–20 KiB (typically ≤ 20 accounts + ≤ 20 active
    leases/parked watchers), well under the 1 MiB response ceiling.

### 1.4 Message & command contracts, 9-tier precedence and Model Evaluator

#### Inbound messages / inputs to `steward:<session_id>`

| Input type | Source | Key payload fields |
| --- | --- | --- |
| `steward.attach` / `steward.config` | Owner / Delegation ingress | `profileId`, `profileRev`, `grants`, `budget`, `parentSessionId?`, `treeRootSessionId`, `treeDepth`, `ownerGen`, `sessionRev`, `snapshot` |
| `session.turn_ended` | `session:<id>` / Hub adapter | `ownerGen`, `sessionRev`, `turnSeq`, `stopReason`, `errorClass`, `effectCertainty`, `dormant`, `statusFooter?`, `changedPaths?` |
| `session.dispatch_refused` | `session:<id>` / Hub adapter | `ownerGen`, `sessionRev`, `reason` (`quota_held` \| `auth_expired` \| `account_unavailable` \| `model_retired` \| `no_slot`), `accountId`, `group`, `resetAtMs?`, `dormant` |
| `session.lifecycle` | `session:<id>` / Hub adapter | `ownerGen`, `sessionRev`, `event` (`worker_crashed_clean` \| `worker_uncertain` \| `permission_pending` \| `permission_cleared` \| `machine_offline` \| `disk_or_mem_pressure` \| `context_limit` \| `agent_switched` \| `agent_switch_failed` \| `cleared` \| `trashed` \| `restored` \| `moved` \| `parent_replaced` \| `parent_deleted`) |
| `session.child_event` | `session:<id>` (parent) | `ownerGen`, `sessionRev`, `childSessionId`, `kind` (`finished` \| `escalated` \| `child_gone`), `status`, `reasonCode`, `sharedCauseKey?`, `unusedBudget?`, `summary` |
| `session.sync` | `session:<id>` / Hub adapter | `ownerGen`, `sessionRev`, full `SessionMirror` (sent on startup, gap recovery, move, or `stale` sync) |
| `session.command_result` | `session:<id>` (or `matrix.effect` pre-Stage 7) | `cmdOpId`, `status` (`accepted` \| `refused` \| `stale`), `reasonCode`, `ownerGen`, `currentSessionRev`, `snapshotDelta?` |
| `capacity.target_reserved` / `capacity.all_saturated` / `capacity.account_available` | `capacity` actor | `reqId`, `leaseId?`, `targetAgentId?`, `expiresAtMs?`, `earliestResetAtMs?`, `skipReasons?` |
| `owner.command` | Owner / narrow MCP | `cmd` (`pin` \| `unpin` \| `off` \| `reset` \| `manual_switch_back` \| `tighten_budget`) |
| `matrix.wake` | Ledger `Wake` | `atMs`, `payload: { kind, caseId, epoch }` |
| `matrix.effect` | Host `scheduler.rs` | `effectId`, `kind` (`steward.model_eval` \| `steward.hub_command` \| `steward.hub_continue`), `outcome` (`applied` \| `not_applied` \| `partially_applied` \| `unknown`), `result` |

#### Closed command set accepted by `session:<id>` (Rust — 6 commands)

Every command carries `{ cmdOpId, expectedOwnerGen, expectedSessionRev, ruleId,
grantUsed, reasonCode }`. `session:<id>` verifies owner, revision, dormancy,
authority, `NeverGrantableCeiling`, safety floors and Claude guards before
committing, and replies `accepted | refused | stale`.

| Command | Rust preconditions in `session:<id>` | Action taken by `session:<id>` |
| --- | --- | --- |
| `SwitchAgent { targetAgentId, leaseId?, mode, digestHint }` | Dormant, zero uncertain effects, `switch_agents` grant, target listed in profile, passes `PlacementFloor`/`SafetyFloor` & Claude Guard A/B | Reserves S2 advance (`cmdOpId`), drives `AdvanceSessionAgent`, writes additive `agent_switched` marker, retains queue & S3 work |
| `Continue { promptText, evidenceRef, causalChainId }` | Idle (`EndTurn`), queue unpaused, `continue_goal` / `verify_deterministic` / `coordinate` grant, within budget | Enqueues 1 bounded prompt (deduped by `cmdOpId`/`causalChainId`); prompt send obeys Class 3 + 30 s spacing |
| `CompactOrRollover { mode: "compact" \| "rollover" }` | Dormant, zero uncertain effects, `rollover_on_context` grant | Triggers deterministic Context Rollover (`context_rollover.rs`) or in-provider `/compact` |
| `RestartWorker { mode: "clean_recycle" }` | Pre-effect clean crash only (zero `MayHaveSent`/`UncertainEffect`, `crashed_drain` exit proven), `restart_on_clean_crash` grant | Clears `failure_hold` once and recycles worker cleanly |
| `ParkSession { mode: "all_exhausted" \| "human_required", reasonCode, sharedCauseKey?, resetAtMs?, details }` | Always allowed (narrowing/safety) | Sets visible Steward park banner & status, emits deduplicated Owner push notification, pauses auto-drain |
| `RecordEscalation { target: "owner" \| "parent", severity, reasonCode, sharedCauseKey?, evidence }` | Always allowed (read/notify only) | `owner` → deduplicated Owner banner/push; `parent` → S3 `peer_notice` / `Message` to `session:<parent>` |

Plus 4 small messages from `steward:<session_id>` to `capacity`:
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
  payload: { kind: "steward.model_eval", analystAgentId, schemaId, packet } }`.
- Rust `EffectHandler` (`("session-steward", "steward.model_eval")`,
  `sends_prompt() == true`) enforces: non-Claude Agent only, tool-less read-only
  structured JSON output, ≤ 12 KiB packet, `daily_limit` reservation, 1-at-a-time
  dispatch and `PROMPT_SPACING = 30s` (`scheduler.rs`), and Class 3 never-repeat.
- When `matrix.effect` returns `outcome: "applied"` with valid JSON, the Pack
  validates against grants/caps and proposes `DoNothing`, `RecordEscalation`,
  or (in `coordinate` mode only) capped `Continue`.
- **Safe decision when no answer comes:** If `outcome` is `"not_applied"`
  (analyst out of quota / held), `"unknown"` (Controller crashed after
  `MayHaveSent` or 300 s `DEADLINE` expired) or invalid JSON — OR if a 360 s
  guard `Wake` fires first — the Pack closes the eval cleanly with `DoNothing`
  (or `RecordEscalation` in `observe` mode), **never re-emitting** a second
  eval for that turn and never blocking Tiers 0–7.
- **Actions a model verdict may NEVER trigger (enforced in Rust):** approve
  permissions/elicitations/`docs.present`, spend unlisted money or pick
  unlisted/Claude/gated models, start OAuth logins, run `git push`/`merge`/
  deploy/publish/PR edits, widen grants/tools/`owns`/floors, override Tier 0
  stops or replay uncertain prompts, delete sessions/worktrees, or raise budgets.

### 1.5 Shipping before Hub Sunset Stage 7/8 (Two-Database Hub Adapter)

Today sessions live in the legacy Hub + main Store, moving to Rust actors in
Stage 7 (non-Claude) and Stage 8 (Claude). Steward ships **before** Stage 7 via
a small temporary adapter (`components/server-runtime/src/server/steward_hub_adapter.rs`,
deleted in Stage 11) following the proven `quota_actor.rs` pattern:

1. **Inbound (Hub → `steward:<session_id>`):** On turn end, pre-dispatch
   refusal, lifecycle/hold change or owner command for a Hub-owned session with
   Steward attached, the adapter posts the **exact same event payload** (`ownerGen
   = 0`, monotonic `sessionRev = hub_state_seq`) via `home.local_turn("steward:<id>",
   op_id = "hub-ev:<id>:<ownerGen>:<rev>:<kind>", payload)` on a bounded async
   channel — never holding the Hub lock and never blocking dispatch.
2. **Outbound (`steward:<session_id>` → Hub, zero collision with Stage 7):**
   While `state.sessionOwner === "hub"`, the Pack does **not** emit a K1
   `Message` to `session:<id>` (which would instantiate a premature `actors`
   row before Stage 7's import!). Instead it emits a K2 Effect handled by the
   adapter:
   - `("session-steward", "steward.hub_command")` — **Class 2 (`Authoritative`)**,
     `sends_prompt() == false`, for `SwitchAgent`, `CompactOrRollover`,
     `RestartWorker`, `ParkSession` and `RecordEscalation`.
   - `("session-steward", "steward.hub_continue")` — **Class 3 (`Unverifiable`)**,
     `sends_prompt() == true`, for `Continue` (so `scheduler.rs` enforces 30 s
     spacing and never-repeat even while Hub-owned!).
   When Stage 7/8 moves the session (`session.lifecycle(moved, owner: "actor",
   ownerGen: N)`), `steward:<session_id>` switches to direct K1 `Message` to
   `session:<id>`. Stage 11 deletes the adapter and unregisters both handlers.
3. **Finding lost messages across the two databases WITHOUT repeating an action:**
   - **Lost Hub → Ledger event (Controller crash after Hub commit, before
     `home.local_turn`):**
     - On Controller startup, on Pack recovery, and whenever `steward:<id>` sees
       a revision gap (`msg.sessionRev > lastSeenRev + 1`) or gets a `stale`
       reply, the adapter sends a full deterministic `session.sync` snapshot
       (current `ownerGen`, `sessionRev`, agent binding, dormancy, queue count,
       active holds, last executed `cmdOpId` watermarks) — identical to
       `quota_actor.rs::repeat`'s `resynced` restore.
     - `steward:<id>` updates its mirror only if `(ownerGen, sessionRev)` is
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
       on `steward.hub_command`: it reads the saved receipt from
       `agent_api_operations` and returns `Reconciled::Settled(saved_reply)` —
       settling K2 and reporting the exact result to `steward:<id>` **without
       repeating the Hub action**!
     - If the crash happened **before** Hub commit, `reconcile()` sees no
       receipt and returns `Reconciled::NotApplied` so Class 2 retries safely;
       Class 3 `steward.hub_continue` never retries on uncertainty (`unknown`),
       preventing duplicate prompts.

### 1.6 Ordering, duplicates, stale revisions and session lifecycle transitions

| Edge case | Concrete handling |
| --- | --- |
| **Out-of-order delivery (`req-ab5309`)** | Every session event carries `(ownerGen, sessionRev)`; `quota` events carry `controlRev`; `machine` events carry `observedAtMs`. `steward:<id>` ignores stale state updates where `(ownerGen, sessionRev) < (lastOwnerGen, lastSessionRev)`. `command_result` matches strictly by `cmdOpId`. |
| **Duplicate messages** | K1 `seen_ops(owner_scope, op_id, request_digest)` replays identical ledger deliveries before `workerd` runs; `steward:<id>` also retains a bounded ring (last 64) of `(ownerGen, sessionRev, kind)` and `settledCmdOpIds` to absorb cross-DB duplicates cleanly. |
| **Decision based on old revision (`stale`)** | `session:<id>` (or Hub adapter) rejects with `status: "stale", currentSessionRev, snapshotDelta`. `steward:<id>` releases any `capacity` lease, updates its mirror, does **not** burn switch/continue budget or anti-flap count, and re-evaluates against the fresh snapshot (capped at 2 stale retries per case). |
| **Hub ↔ Actor move while a case is open** | Active `Executing` commands hold a session work lease / advance reservation, so `chg-n24pzc`'s move waits until that command settles (never moving mid-switch). Dormant open cases (`ParkedAllExhausted`, `ActiveFallback`, pending `Wake`) survive the move: Core sends `session.lifecycle(moved, owner, ownerGen, sessionRev, snapshot)`, incrementing `ownerGen`. Any pre-move in-flight command fails `stale`, releases its lease, and Steward resumes seamlessly on the new owner (works identically for Actor → Hub rollback!). |
| **Fork (`session_fork`) while a case is open** | Open cases, active `capacity` lease, pending wakes and anti-flap window stay on `steward:<parent>`. The forked child starts fresh (`Idle`) inheriting only the profile binding (and sliced budget if delegated), never cloning open cases or pending commands. |
| **Clear (`clear_conversation`) while a case is open** | Refused while an advance reservation is actively executing; otherwise sends `session.lifecycle(cleared, sessionRev)`. `steward:<id>` cancels open cases/wakes, releases any `capacity` lease, resets goal turn count (interactive owner clear), and preserves profile binding, `pinned` flag and short-window anti-flap counters. |
| **Trash & Restore (`req-6d2x7a`) while a case is open** | `library` reserves the idle session; `session.lifecycle(trashed, trashEpoch)` puts `steward:<id>` into `SuspendedTrashed`, releases any `capacity` lease, unsubscribes from `capacity`, and ignores future wakes until `restored` resets to `Idle` + fresh sync. |
| **Permanent Delete / Purge (`req-6d2x7e`, `req-hs7a09`)** | `library` tombstones `steward:<id>` in the same deletion set as `session:<id>` and records both actor IDs in the external deleted-actor journal beside `home-epoch.json` (preventing restore resurrection). `drop_deleted` / `cancel_deleted` purge queued deliveries/wakes/effects; any held `capacity` lease expires in ≤ 60 s or on `"undeliverable"`. |

### 1.7 Pack upgrades and rollbacks while cases are open

- **Live Blue/Green upgrade (`req-ab5306`):** `DeployActivator` pre-warms the
  candidate `workerd` process for `session-steward`, verifies health, and flips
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

Scenario: Parent `session:P` delegated task T to `session:C` (on `codex-acct-1`,
Astra Medium, `steward:C` attached with owner profile `[codex-acct-1,
antigravity-acct-1 (Neon High), antigravity-acct-2 (Neon High)]`,
`max_auto_switches = 2`). While 5 sibling sessions also lose `codex-acct-1`,
`session:C`'s queued Turn 5 hits `QuotaHolds` at `sessionRev = 14`.

```mermaid
sequenceDiagram
    participant Q as quota:codex-acct-1
    participant CAP as capacity
    participant SC as session:C (Rust)
    participant STC as steward:C (TS Pack)
    participant M as Machine (S2 Advance)
    participant SP as session:P (Parent)

    Q->>CAP: account_held(codex-acct-1, resetAtMs)
    SC->>STC: dispatch_refused(rev=14, quota_held, dormant=true) [CP1, CP2]
    Note over STC: Tier 0-3 clear; Tier 4 matches; filter floors + Band 3 -> [agy-1, agy-2] [CP3]
    STC->>CAP: ReserveSwitchTarget(reqId, [agy-1, agy-2]) + 90s Wake [CP4]
    Note over CAP: agy-1 took 3 leases; picks agy-2 and commits 60s lease-C-1
    CAP->>STC: TargetReserved(reqId, lease-C-1, agy-2-neon) [CP5]
    STC->>SC: SwitchAgent(cmdOpId=sw-C-1, expectedRev=14, agy-2-neon, lease-C-1) [CP6]
    Note over SC: Rust re-checks rev, dormancy, grants, floors, Claude guard; reserves S2 advance
    SC->>STC: command_result(sw-C-1, accepted)
    SC->>M: AdvanceSessionAgent(sw-C-1, agy-2-neon) [CP7]
    M-->>SC: committed (agent_switched marker) [CP8]
    SC->>STC: lifecycle(agent_switched, rev=15)
    SC->>M: Dispatch Turn 5 once + <=10 KiB Turn-0 digest [CP9]
    STC->>CAP: ConfirmSwitch(lease-C-1)
    Note over STC: Routine switch silent to Parent; switches_used = 1/2
    M-->>SC: Turn 5 STATUS: done + EVIDENCE
    SC->>SP: S3 peer_notice (done, summary: switched=1)

    Note over STC,SP: Alt: if capacity replies AllSaturated(earliestResetAtMs):
    STC->>SC: ParkSession(all_exhausted) + RecordEscalation(parent) + 1 Wake [CP10]
    SC->>SP: S3 peer_notice (all_candidates_exhausted, resetAtMs)
```

| Crash point | Durable state on reopen | Recovery (zero lost / repeated actions) |
| --- | --- | --- |
| **CP1** Before `session:C` commits `dispatch_refused` | Turn 5 remains unclaimed in `session:C`'s durable queue (`req-hd4k8w`) | Queue scan re-hits `QuotaHolds` and emits `dispatch_refused`. Zero sends occurred. |
| **CP2** After `session:C` commits message, before `steward:C` runs | Delivery row sits in `deliveries` (pre-Stage 7: Hub gap triggers `session.sync` on startup) | `driver.rs` delivers once with stable `op_id`. |
| **CP3** Inside `workerd` before `steward:C` K1 commit | `deliveries` row still queued (`delivery.rs` removes only inside committing tx) | `driver.rs` retries pure evaluation once; zero state/messages committed. |
| **CP4** After `steward:C` commits `WaitingLease`, before `capacity` runs | `ReserveSwitchTarget` queued in `deliveries`; 90 s guard `Wake` armed | `driver.rs` delivers to `capacity`; `reqId` deduplicates any retry. |
| **CP5** After `capacity` commits 60 s `lease-C-1`, before `steward:C` consumes reply | `TargetReserved` in `deliveries` | Delivered on restart; if outage > 60 s, lease expires cleanly and 90 s `Wake` re-requests without leaking a slot. |
| **CP6** After `steward:C` commits `CommandSent(sw-C-1)`, before `session:C` / Hub commits | Message in `deliveries` (or pre-Stage 7 Class 2 `steward.hub_command` in `effects`) | Retried with same `cmdOpId`. Pre-Stage 7 `reconcile()` checks `agent_api_operations` so an already-committed Hub command is never repeated; if rev moved to 15, `stale` releases `lease-C-1` without burning budget. |
| **CP7** During S1/S2 `planned` / `stop_requested` / `machine_advanced` | S1 `session_agent_advances` + `restore_agent_advance_reservations` (`req-sg1a07`) | `AgentAdvanceDriver::drive(C, sw-C-1, Resume)` finishes forward to `committed` or aborts only on Machine pre-effect tombstone. Queue stays fenced. |
| **CP8** After S1 `committed`, before `steward:C` notified and Turn 5 sent | S1 row `committed`; single `agent_switched` marker written; Turn 5 still queued | `drive(..., Resume)` returns `Committed` idempotently; `session:C` notifies `steward:C`, releases fence, dispatches Turn 5 **once** with `Carrier` CAS digest. |
| **CP9** After Turn 5 reaches `MayHaveSent` on `agy-2-neon` | Prompt in K2 `MayHaveSent` / `AbandonedUnknown` (`req-ab5303`, `req-hs7a03`) | `session:C` emits `worker_uncertain` → `steward:C` Tier 0 parks (`human_required`) and escalates directly to **Owner** (never wakes Parent, never replays Turn 5). |
| **CP10** While `ParkedAllExhausted` with armed `Wake` | `wakes` row `matrix.wake.<epoch>.<id>` + `WatchAccounts` on `capacity` | Fires once after restart (or restore epoch bump); re-evaluates with zero synthetic probes and resumes through `capacity` staggered release. |

## 2. Is This a Supervisor Tree?

**Short answer: Yes in structure and escalation path; No in restart semantics.**

Matrix uses a **two-layer, domain-adapted supervision tree**:
- **Layer 1 — Always-on Process Supervision (Rust Core & Machine):**
  `src/supervisor.rs` (`docs/architecture/03-supervisor.md`), `crashed_drain`,
  `worker_execution.rs` replay, `child_capacity` and `DeployActivator`
  Blue/Green pools. Always on, deterministic, owns worker process life, exit
  proofs, cgroup caps and transport reconnects.
- **Layer 2 — Optional Task Supervision Tree (Delegation Tree +
  `steward:<session_id>` Pack actors):** Rooted at the **Owner** (equivalent to
  Akka's root guardian). The delegation hierarchy IS the supervision tree: a
  task fault is handled at the nearest attached `steward:<session_id>` within
  its grants and budget, and escalates upward along authoritative parent links
  when unresolved — skipping sessions without a Steward straight up to the next
  supervising ancestor and ultimately to the Owner.

### Check and refinement of the planner's view

The planner's model holds, with **two explicit refinements**:
1. **Owner-only faults jump straight to the root (Owner):** Tool permissions,
   elicitations, `docs.present`, account `needs_reauth`/`Blocked`/`PolicyViolation`,
   host disk/memory/offline alerts and `UncertainEffect` (`MayHaveSent` /
   `AbandonedUnknown`) bypass intermediate parent sessions and Stewards so
   human-only interruptions never burn parent tokens.
2. **Unsupervised child → parent's Steward acts at the parent's level:** When a
   child session `session:C` has **no** attached Steward and fails, `session:C`
   emits its terminal/parked S3 `peer_notice` to `session:P`, which forwards
   `session.child_event` to `steward:P`. `steward:P` handles it **at P's level**
   (waking `session:P` once or escalating to P's parent/Owner) — it **never**
   reaches into `session:C` to mutate C directly. To switch C in place, P
   attaches an owner-approved Steward profile to C at creation.

### What transfers from OTP / Akka / Temporal — and what does NOT

| Concept | Origin | In Matrix |
| --- | --- | --- |
| **Worker vs supervisor separation** | Erlang/OTP, Akka | **Adopted:** `session:<id>` executes turns/work; `steward:<id>` owns fault policy; Layer 1 process supervision stays separate from Layer 2 task supervision. |
| **Sliding-window intensity cap → escalate** | Erlang/OTP (`intensity`/`period`) | **Adopted:** 3 switches/30 m, 5/2 h; 2 clean restarts/10 m; 3 transient fails/10 m → escalate upward instead of looping. |
| **Stop-by-default & per-child strategy** | Akka Typed, Temporal `ParentClosePolicy` | **Adopted:** Steward is Off by default; unknown/uncertain faults stop/park; each child gets its own optional Steward profile, budget slice and close behaviour. |
| **`Continue-As-New` preserves children** | Temporal | **Adopted:** Parent S2 `SwitchAgent` and Replace (`req-6d2x7r`) keep running children undisturbed. |
| **"Let it crash" / clean-state restart** | Erlang/OTP, Akka Classic | **Rejected:** Coding sessions carry conversation history, mutable git worktrees and non-idempotent tool effects; replaying a prompt can corrupt files or cost money, retrying an empty account fails again, and many faults are progress/semantic rather than crashes. Directives are **Switch, Wait, Continue, Compact/Rollover, Clean-Recycle (pre-effect only), Escalate, Park/Stop** — never blind restart. |

### `one_for_one`, `rest_for_one` and `one_for_all` for delegated work

Because sibling coding sessions own distinct git worktrees and paid work,
Matrix **never** performs OTP's automatic "kill and restart all siblings":

| OTP strategy | Meaning in Matrix delegated work | Automatic? |
| --- | --- | --- |
| **`one_for_one` (Default)** | One child hits quota, crashes or blocks; **only that child** switches, waits, continues or parks. Parallel siblings keep running untouched. | **Yes (default)** in per-session `steward:<child>`. |
| **`rest_for_one` (Sequential pipeline A → B → C)** | Never wipes running worktrees. Means **dependency-gated pause**: if upstream A fails permanently or changes its output contract, unstarted downstream tasks B and C are held/not dispatched (and already-running dependents are notified via Parent rather than killed mid-edit). | **Pause unstarted downstream only** (in `swarm:<id>` task DAG `blocked_by`, `workflow:<id>` stages, or Parent wave gating). |
| **`one_for_all` (Atomic tightly-coupled wave)** | Never restarts siblings. Means **opt-in fail-fast wave pause**: if one critical member hits terminal `blocked`/`budget_exceeded`/`uncertain_effect`, Parent / `swarm:<id>` / `workflow:<id>` stops queueing *new* turns on remaining wave members to stop wasting quota, leaves worktrees intact, and escalates to Parent/Owner. | **Opt-in wave flag only** (`pause_siblings_on_terminal_failure`); never automatic in `steward:<child>`. |

### What happens to children when their parent changes state

| Parent `session:P` event | Effect on children (`session:C`, S3 `call:<id>`, `task:<id>`, `swarm`, `workflow`) |
| --- | --- |
| **Switched in place (`SwitchAgent`)** | **Unaffected — keep running** (Temporal `Continue-As-New`). S3 watches, notices and durable approvals stay keyed to `session:P`'s `session_id` and deliver once to the new Agent. |
| **Out of quota / `ParkedAllExhausted`** | **Keep running** (especially on other Accounts/Providers). Child completion/escalation notices queue durably in S3 `peer_notices` and deliver when `session:P` switches or resets. |
| **Replaced (`Continue in new agent`, `req-6d2x7r`)** | **Keep running; re-homed automatically** to the live continuation via `Continuations::successor` (`src/core/session_parent.rs:146-180`). |
| **Stopped / mid-turn cancel** | **Keep running by default** (except native CLI subagents tied to the killed worker, explicit "Stop children" action, or Plan-mode transition per `subagents/cancel.rs:60`). |
| **Cleared (`clear_conversation`)** | **Active delegated children are NOT auto-killed**; UI warns of active children, `steward:P` clears its own open cases, S3 watches stay unless explicitly cancelled. |
| **Trashed (`req-6d2x7a`–`7c`)** | **Atomic idle-only refusal (`req-6d2x7b`):** any working child/call/task/workflow refuses the whole Trash batch. Once idle, sidebar descendants Trash atomically (`req-6d2x7c`) and their Stewards enter `SuspendedTrashed`. |
| **Permanently deleted / purged (`req-6d2x7e`)** | Batch members delete **children first, root last**, tombstoning each `steward:<id>` alongside `session:<id>`. Direct single-row parent delete triggers the Orphan policy below. |

### Shared-cause failures across many branches (e.g. an account runs out)

A pure vertical tree would turn one exhausted account shared by 8 branches into
8 escalation storms and 8 collisions on one fallback account. Matrix solves
this by pairing the vertical **delegation tree** with the horizontal
**`quota:<account>` → `capacity` resource layer**:
1. **Single authoritative hold:** The first refusal records the hold once in
   `quota:<account>` and notifies singleton `capacity` once.
2. **Coordinated spreading:** Each affected `steward:<node>` asks `capacity`
   for a 60 s `SwitchLease`; `capacity` spreads all branches across available
   targets (and enforces Claude's 1-at-a-time cap) in one serialized actor.
3. **Alert coalescing (`sharedCauseKey`):** Clean switches stay silent to
   parents. When multiple branches park on the same `sharedCauseKey` (e.g.
   `account:<id>:<group>` or `machine:<id>`), `steward:P` coalesces sibling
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
2. **Single-handler non-amplification:** Once a child's `steward:C` exhausts
   its local attempts and escalates (`switch_limit_reached`, `crash_loop`,
   `budget_exceeded`), that escalation is terminal for that child. `steward:P`
   never retries the failed child automatically; it may wake `session:P` at
   most once (charged to P's `max_continues`) or escalate to Owner. Across
   planner re-delegations, `task_attempt` caps total retries of one `task_id`
   at **2** across the whole tree.
3. **Tree-wide monotonic budget escrow (`TreeBudget`):** Every root session
   sets a tree ceiling (`tree_max_turns`, `tree_max_auto_switches` default 10/2h,
   `tree_max_continues`, `tree_max_evals`, `tree_deadline_at_ms`,
   `tree_max_estimated_usd`). Delegating to child C **subtracts (escrows)** C's
   `StewardBudget` from P's remaining allowance; when C finishes, unused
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
    are **never killed mid-turn and never auto-deleted**. Instead, `steward:C`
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
- `steward:<session_id>` stores only immutable `treeRootSessionId` and
  `treeDepth` (`0..=3`) for O(1) budget/depth checks without walking parent
  chains at runtime.

## 3. Case Catalogue

Grounded in real codebase signals, specs, tests and incidents:

| Category & Case | Signal | Reliability | Action | Decider | Limit | Risk | Existing code |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Capacity: Quota used up** | Active `QuotaHolds` on `(account, group)`; cached `usedPercent >= 100`; Codex `ordinaryUsageAllowed == false` / `rateLimitReachedType != null` / `spendControlReached == true`; DeepSeek `isAvailable == false` | High | `ReserveSwitchTarget` → `SwitchAgent`, or `ParkSession(all_exhausted)` + 1 durable `Wake` at `earliestResetAtMs` + `WatchAccounts` | Fixed rule (Pack + `capacity`) | 3 switches/30m, 5/2h; zero synthetic probes | Quality drop or cold cache write (mitigated by `capability_floor`, manual return) | Partial: `QuotaHolds`, `quota_actor.rs`, `sol_delegation/gate/quota.rs`; no auto-switch |
| **Capacity: Quota nearly used up** | Fresh cached usage ≥ 95% (`conserve_headroom` opt-in); stale/missing usage never triggers | Medium (cache lag; zero polls) | `ReserveSwitchTarget` → `SwitchAgent` at next dormant boundary | Fixed rule | Same switch cap; freshness gate (`req-v2a107`) | Premature switch on stale cache (mitigated by opt-in + freshness gate) | Partial: usage collectors + `usage/pools.rs` |
| **Capacity: Rate limit (429)** | `antigravity_backend_refusal:rate_limited`, Claude `BackoffVerdict::Hopeless` / ACP `-32003`, Matrix-Pi `_meta.quota.rate_limit` `last_429`, normalized Codex `429` | High | Record `(account, group)` hold in `quota:<account>` (account-wide for Claude). If proven `not_dispatched` (non-Claude): `SwitchAgent` then dispatch once. If post-`MayHaveSent`: park failed prompt as recovery draft, `SwitchAgent` dormant for future turns | Fixed rule | Hold until `reset_ms` (fallback 1h); never replay uncertain prompt | Double side effects if replayed (blocked by Rust `MayHaveSent` fence) | Partial: `controls/reconcile.rs` (Antigravity only); `acp.rs` detects Claude `Hopeless` |
| **Capacity: Provider overload (529/503)** | Codex `provider-overloaded` (`serverOverloaded`), Anthropic `529`, HTTP `500/502/503/504`, `antigravity_step_failed` 5xx/network | Medium (often transient) | Keep worker alive; increment `(account, provider, group)` window; after 3 consecutive failures in 10m open circuit (5m → 30m) and `SwitchAgent` when dormant | Fixed rule | 3 failures/10m; backoff 5m → 30m; no mid-turn replay | Flapping on blips (mitigated by 3-fail window) | Partial: `provider-overloaded` keeps worker alive (`acp_session_conformance_tests.rs:1867`) |
| **Capacity: Model retired** | `model_retired` (e.g. `gpt-6.2-*`), `MODEL_NOT_FOUND` non-recoverable step error | High | `SwitchAgent` to listed replacement in same band, else `ParkSession` + `RecordEscalation(owner)` | Fixed rule | 1 switch per retirement; never pick unlisted model | Silent tier shift (mitigated by `capability_floor`) | Partial: Controller rejects `model_retired` for new work |
| **Capacity: No worker slot** | `capacity_waiters` lane full; `child_capacity.rs` (`8 active / 32 total`); browser `occupied_slots >= max_instances` | High | Wait in reservation lane + `Wake` at deadline; if deadline exceeded → `RecordEscalation(parent/owner)` | Fixed rule | Bounded wait TTL; never bypass admission lock order | Starvation if caps bypassed | Yes: `capacity_waiters`, `child_capacity.rs` |
| **Account: Login expired** | ACP `-32000`, `isAuthStepFailure` (401/403), `token_expired`, `AuthenticationRequired`, `needs_reauth` | High | Mark Account `needs_reauth` (never auto-login); `SwitchAgent` to healthy candidate on **different** Account + `RecordEscalation(owner)` advisory | Fixed rule (Person re-auths) | 1 auth-mark; zero login loops | Credential lockout (prevented by immediate mark) | Partial: error codes logged; no cross-account switch |
| **Account: Held / unavailable** | `AccountState::{VerificationRequired, LocationUnsupported, Suspended}` | High | Keep Account fenced/stopped; `SwitchAgent` to healthy candidate on different Account, else `ParkSession` + `RecordEscalation(owner)` | Fixed rule (Person recovers) | Same switch cap; never touch held Account | Violating vendor restriction | Yes for fencing (`account_controls.rs`); no switch |
| **Account: Revoked / `Blocked` / `PolicyViolation`** | `AccountState::Blocked`, `AccountState::NeedsAttention` (`antigravity_policy_violation:*`), `revoking == true` or `enabled == false` | High (authoritative safety stop) | **Hard stop (Tier 0):** `ParkSession(human_required)` + `RecordEscalation(owner)`. Never auto-switch around kill switch or tool-gate escape | Fixed rule → Person | Zero automatic retries or switches | Routing around emergency kill switch | Yes: `account_controls.rs` stops units |
| **Runtime: Single worker crash** | `Status::Crashed` or `provider-empty-stream` / `provider-stream-interrupted` / `provider-incomplete-tool-call` with **no** `MayHaveSent` / uncertain effect | High | If `restart_on_clean_crash` granted & pre-effect: wait for `crashed_drain` exit proof, then `RestartWorker(clean_recycle)`. If mid-turn activity occurred → Uncertain Outcome | Fixed rule | Max 2 clean restarts in 10m | Replaying partial effects (blocked by Rust pre-effect gate) | Partial: `crashed_drain.rs`, `failure_hold` (`turn_lifecycle.rs`) |
| **Runtime: Worker crash loop** | ≥ 2 clean crashes in 10m on same Agent/Provider, or repeated startup failure (`startup_failure.rs`) | High | If Provider-specific & fallback exists: `SwitchAgent` once; else `ParkSession(human_required)` + `RecordEscalation(owner/parent)` | Fixed rule → Person | Hard stop after 2 restarts + 1 switch | Spawn thrash burning CPU/RAM | Partial: `startup_failure.rs` auto-trashes never-worked children |
| **Runtime: Machine offline** | Runtime or workspace Machine disconnected (`machine_control`); `egress_facts` expired (>90s) | High | Workspace Machine offline → Wait + `RecordEscalation(owner)` (15m / on demand). Split runtime Machine offline → skip candidates on it (Slice 5 for cross-Machine handoff) | Fixed rule → Person | Never relax OVH pin or `egress_facts` freshness | Moving Claude off OVH or stranding uncommitted files | Partial: `peer_notices.rs` 15m alert; `machine_control` |
| **Runtime: Transient disconnect** | Controller restart or Machine WS drop (2026-11-23 37s outage, `docs/uncertain-effect-recovery.md`) | High | Do nothing / Wait while worker `Invocation.operation_id` replay (≤180s) & L1/L1b run | Fixed rule (Transport) | 180s worker bound → else Uncertain Outcome | Premature switch causing duplicate effects | Yes: `worker_execution.rs`, keeper `ledger.rs`, L1/L1b |
| **Runtime: Disk or memory pressure** | `HostResources::below_disk_watermark()`, low `memory_headroom_bytes`, cgroup OOM (`MemoryMax`) | High | Pause new switches/turns on stressed Machine (Wait), `RecordEscalation(owner)` if sustained; host urgent retention runs separately | Fixed rule → Person | Never spawn extra workers on stressed host | SQLite/worktree corruption or OOM cascade | Partial: `host_resources.rs`, `background_jobs.rs` |
| **Runtime: Turn with uncertain outcome** | `MayHaveSent` without receipt, `AbandonedUnknown` (`req-ab5303`), `session_delivery_hold:*`, `cowboy.uncertain_effect` (F1–F7), crash after tool/output | High | **Hard stop (Tier 0):** `ParkSession(human_required)` + `RecordEscalation(owner)`. Never auto-switch or replay | Fixed rule → Person | Zero auto-retries until owner acks | Duplicate file edits, commits or external side effects | Yes: `uncertain-effect-recovery.md`, K2 `AbandonedUnknown` |
| **Context: Too large / cold cache** | `provider-context-limit`; or idle cache age > `default_idle_minutes(provider)` with large context | High | If `rollover_on_context` granted & dormant: `CompactOrRollover(rollover)` (≤10 KiB Turn-0 digest). Else `RecordEscalation(owner)` | Fixed rule | Max 1 rollover per 15m / turn seq | Losing nuance (mitigated by digest + `sessions.search` pointers) | Yes: `context_rollover.rs`, `session_context_digest.rs` |
| **Context: Compaction failed** | In-provider `/compact` error or immediate repeat `provider-context-limit` | High | If `rollover_on_context` granted: `CompactOrRollover(rollover)` once; if still failing → `ParkSession` + `RecordEscalation(owner)` | Fixed rule → Person | Max 1 fallback rollover | Infinite failed compaction loop | Partial: error surfaced only |
| **Context: Compaction lost the task** | Post-compaction reply diverges from opening objective or drops explicit constraints | Low–Medium (semantic) | Tier 8 Class 3 `steward.model_eval` compares goal vs post-compaction reply; if drifted → `Continue` (re-inject goal anchor) or `RecordEscalation` | Model (advisory) → Rust gate | Max 1 anchor per compaction; skips at 0 quota | False-positive nudge (mitigated by `observe` default + cap) | No |
| **Behaviour: No progress / silent stall** | Idle past threshold with open goal, Swarm member idle >180s (`req-e1000r`), or delegated child idle >30m (`peer_notices.rs`) | Medium | In goal/Swarm mode: 1 bounded `Continue` status check (if granted), else `RecordEscalation(parent/owner)` | Fixed rule (optional Tier 8 eval) | Max 1 stall nudge per idle gap; `MAX_REMINDERS=3` | Nagging a legitimately waiting session | Partial: Swarm 180s watchdog; `peer_notices.rs` 30m reminder |
| **Behaviour: Repeating itself** | ≥3 identical tool-call/error fingerprints across consecutive turns, or identical failed command repeated without intervening edit | Medium–High | First hit: `Continue` ("loop detected; change approach or report `STATUS: blocked`"); recurrence → `ParkSession` + `RecordEscalation(parent/owner)` | Fixed rule | 1 nudge, then hard park | Burning full budget in retry loop | Partial: `antigravity-acp` caps in-turn retries at 2 |
| **Behaviour: Asking when it should act** | Delegated executor asks human instead of `STATUS: needs_context`, or asks to confirm already-authorized routine step (`docs/superagent-usage-patterns-2026-11.md` Finding 2) | Low–Medium (semantic; high risk) | `observe` → `RecordEscalation(parent)`. `coordinate` (delegated only): Tier 8 eval confirms zero approval/risk boundary crossed → max 1 `Continue`; **any** ambiguity → `RecordEscalation(owner/parent)` | Model (advisory) + Rust ceiling | Max 1 nudge/task; **never** bypasses real approvals | Violating owner approval boundary (Finding 5) — fails closed | Partial: `superagent` `delivery.follow-through` (unused in prod) |
| **Behaviour: Stopping before work is done** | Normal `EndTurn` reporting one batch done while accepted scope or review findings remain (Finding 1) | Medium (semantic) | Tier 8 Class 3 `steward.model_eval` checks opening scope vs last reply; `observe` → escalate; `coordinate` → bounded `Continue` | Model (advisory) → Rust gate | Max `max_continues` (default 3)/task; skips at 0 quota | Extra turns when owner wanted to stop (opt-in + cap + Pin/Off) | Partial: `superagent` `work.scope-continuation` (unused in prod) |
| **Behaviour: Claiming completion without evidence** | Delegated `STATUS: done` with empty `EVIDENCE:`, dirty git tree, or missing commit hash; semantic check (Finding 3) | High (structural) / Medium (semantic) | Tier 7 check: dirty tree or empty `EVIDENCE:` → 1 `Continue`, then `RecordEscalation(parent)`. Optional Tier 8 semantic check | Fixed rule (structural); optional Model | Max 1 structural nudge, then escalate | False reject on research-only tasks (checks task mode/`owns`) | Partial: workflow `Finish` checks clean git (`req-e1000q`) |
| **Behaviour: Leaving assigned files** | `git diff --name-only <base>..HEAD` + dirty paths outside delegation `owns` globs | High | Tier 7 rule: 1 `Continue` listing out-of-scope paths; if unresolved → `ParkSession` + `RecordEscalation(parent)` | Fixed rule | Max 1 corrective nudge, then hard park | Breaking sibling parallel worktrees | No (`owns` is informational today) |
| **Behaviour: Model refusal / bad input** | `StopReason::Refusal`, `antigravity_prompt_rejected:image_answer`, `400 INVALID_ARGUMENT` | High | **Never auto-switch**, never rewrite prompt; no-op (or `RecordEscalation(parent)` if delegated) | Fixed rule → Person | Zero auto-retries or switches | Safety-policy evasion | Yes (`acp_prompt_finish.rs`) |
| **Waiting: Permission or question pending** | Native tool permission, elicitation, `docs.present`, `managed_call_approvals` | High | Wait + `RecordEscalation(owner)` (2m reminder, max 3). Never wake Parent, never auto-approve | Fixed rule → Person | Max 3 reminders; zero auto-approvals | Unauthorized tool/spend execution | Yes (`peer_notices.rs`, `managed_call_approvals`) |
| **Waiting: Background job finished, nobody continuing** | S3 `peer_notices` / `approval_notices` / background command completed while session idle | High | Ensure unclaimed notice dispatches once when queue unpaused, or `Continue` if goal active | Fixed rule | At-most-once via S3 notice ledger; respects `queue_paused` | Duplicate notice delivery | Partial: S3 (`chg-0hf36e`) designed |
| **Waiting: Waiting for a child that is gone** | Active `peer_watches` / parent waiting on child session, subagent or workflow that became `trashed`, `deleted`, `failed` or auto-trashed | High | `session:<parent>` forwards `child_gone` → `RecordEscalation(parent)` / `Continue` parent with factual status | Fixed rule | Once per missing child ID | Parent waiting 24h for dead child | Partial: `peer_watches` 24h TTL; `startup_failure.rs` |
| **Delegation: Executor failed** | Startup auto-trash vs runtime failure (`STATUS: blocked` / `needs_context` / crash loop / missing `STATUS`) | High | Missing `STATUS` footer only → 1 deterministic `Continue`. `blocked` / `needs_context` / fatal → `ParkSession` + `RecordEscalation(parent)` | Fixed rule → Parent | Max 1 format nudge; never guess `QUESTION:` answers | Hiding real blocker | Partial: `startup_failure.rs`, `peer_notices.rs` |
| **Delegation: Wrong model for task** | `.matrix/risk.toml` traits hit `models/agents/*.json` `avoid` facts (`security_topic_interruptions`, `ui_design`), or repeated failures on Band 1–2 | Medium–High (traits) / Low (judgment) | Static trait clash with better listed Agent → `SwitchAgent` dormant. Capability judgment → `RecordEscalation(parent)` — never silently upgrade into gated tiers (`Fable`, `Astra > high`) | Fixed rule (traits); Parent/Person (tier upgrade) | Never upgrade into gated/unlisted model | Cost blowup or gated-model violation (`chg-tn61bc` Inv. 5) | Partial: `models/agents/*.json` `avoid` facts exist |
| **Delegation: Budget or deadline exceeded** | `session_turn_budget:*`, `GoalStatus::Limited`, Steward `max_turns` / `max_auto_switches` / `max_continues` / `max_evals` / `deadline_at_ms` / `max_estimated_usd` | High | `ParkSession(human_required, "budget_exceeded")` + `RecordEscalation(parent/owner)` | Fixed rule → Parent/Person | Hard monotonic ceiling across switches/restarts | Runaway spend or infinite loops | Partial: `effort_store.rs`, `delegation_goal.rs` |
| **Delegation: Result needs a check** | Child reached `STATUS: done` on task requiring verification/review | High | Child Tier 7 checks `owns`, clean commit, `EVIDENCE:`. Independent review → `RecordEscalation(parent)` so Parent calls `review.start` (Steward never starts reviews or spawns agents) | Fixed rule → Parent | Child Steward never starts reviews or delegates | Uncontrolled review loops | Partial: `docs/sessions-delegate.md` |
| **Goal: Long work over many turns** | Active `continue_goal` grant (`objective`, completion predicate / terminal `STATUS`), normal `EndTurn` without terminal `STATUS` | High | Tiers 0–7 clear & budget remaining → `Continue` with bounded goal prompt (or `ParkSession` + `RecordEscalation` on terminal `STATUS` / budget cap) | Fixed rule (optional Tier 8 eval for unstructured owner goals) | `max_turns`, `deadline_at_ms`, `token_budget`, `max_continues` | Runaway loop (strict budget + 1-tap Stop/Pin) | Partial: Codex-only `delegation_goal.rs` |

### Cases that do NOT belong in Session Steward

1. Host OS, NixOS, firewall, networking or disk-repair maintenance (owned by
   Columbus/host operators; Steward only observes pressure and parks).
2. OAuth logins, browser auth, CAPTCHAs or credential refresh (person-only).
3. Approving tool permissions, spend/quota raises, restricted models, pushes,
   merges, deploys or external PR actions.
4. Direct workspace edits or Git conflict resolution (Steward never writes
   files or runs shell commands).
5. Mutating `PlacementFloor`, `SafetyFloor`, OVH Claude pins or
   `machine-floor.toml`.
6. Rewriting prompts to evade `StopReason::Refusal`.
7. Cross-owner mutations, deleting other sessions, or cross-Machine workspace
   migration (re-delegation onto another Machine belongs to the Parent).
8. Per-token / mid-stream delta policing or low-level RPC replay (`Invocation.operation_id`,
   L1/L1b, `crashed_drain` stay in Worker/Machine/Runtime).

## 4. Authority, Owner Grants and Delegation Model

### Subset invariant and `StewardGrants`

Every action enforced in Rust `session:<id>` satisfies:

`effective_rights = owner_effective_policy ∩ profile_grants ∩ parent_sub_budget ∩ (¬NeverGrantableCeiling)`

Steward Profiles (`sp-<6-char>` via `model::short_id`) are **person-only** to
create, edit or delete (`owner_only_preference`, `req-a8k4mc` and `chg-dn35k8`
Decision 33, enforced on HTTP and MCP), defaulting to **Off** globally, per
folder (`DefaultKey::StewardProfileId`) and per session:

| Grant | Schema | Default | Authorizes |
| --- | --- | --- | --- |
| `switch_agents` | `Option<FailoverConfig>` (`candidates: agent_id[1..=8]`, `capability_floor`, `trigger`, `return_policy`) | `None` | Dormant S2 switch strictly among owner-listed Agents (Claude & `billing == "api"` require explicit listing + warning chip). |
| `restart_on_clean_crash` | `Option<RestartGrant>` (`max_restarts_per_10m`, default 2) | `None` | Clean pre-effect worker recycle after `crashed_drain` exit proof. |
| `rollover_on_context` | `bool` | `false` | Deterministic Context Rollover on `provider-context-limit` or cold cache. |
| `verify_deterministic` | `Option<VerifyGrant>` (`check_owns`, `check_status_evidence`, `max_nudges`, default 1) | `None` | Deterministic git-diff / `STATUS` / `EVIDENCE` checks with capped `Continue` or `RecordEscalation(parent)`. |
| `continue_goal` | `Option<GoalGrant>` (`max_turns`, `deadline_ms`, `token_budget`) | `None` | Multi-turn continuation until terminal `STATUS` / completion predicate or budget cap. |
| `model_review_behaviour` | `Option<ModelEvalGrant>` (`analyst_agent_id`, `mode: observe \| coordinate`, `max_evals`, `max_continues`, `pattern_ids[]`) | `None` | Tier 8 Class 3 read-only semantic check via explicit non-Claude Agent; `observe` escalates only, `coordinate` may emit capped `Continue`. |

Plus `allow_for_delegated_children: bool` (default `false` whenever Claude or
paid APIs are listed). AI agents over Matrix MCP may only **read** state,
**narrow** their own session (`pinned: true`, `steward: off`, tighten budget),
or attach an owner-approved delegable profile within their remaining sub-budget.

### Compiled `NeverGrantableCeiling` (enforced in Rust `session:<id>` & `scheduler.rs`)

Impossible to grant via any profile, Pack version, MCP call or delegation brief:
never approve permissions/elicitations/`docs.present`; never spend unlisted
money or pick unlisted/Claude/gated Agents (`claude-fable-*`, `gpt-6.3-astra`
above `high`); never sign in or refresh OAuth; never push/merge/deploy/publish/
edit PRs; never widen tools, MCP, sandbox, `owns` or safety floors; never
replay uncertain effects (`MayHaveSent`/`AbandonedUnknown`/`uncertain_effect`)
or bypass `Blocked`/`PolicyViolation`/`Pinned`/`Off`; never delete sessions or
worktrees.

### How grants and activity are shown

- **Settings → Steward Profiles:** Plain-English toggle list for the 6 grants,
  ordered Agent list with amber warning chips on Claude, paid APIs and
  `coordinate` nudges, plus owner default selector.
- **Folder & Session Settings:** Sparse inheritance (`inherit` | `off` |
  `sp-…`) via `DefaultKey::StewardProfileId`, plus 1-tap **Pin current agent**.
- **Session Header (Desktop) / Pill + Bottom Sheet (Phone):** Active profile +
  grant summary badges (`Steward: Coding · Switch`), remaining budgets
  (`Switches 1/3`, `Goal 4/20`), **[Switch back]**, **[Pin here]**, **[Turn off]**.
- **Delegation Card & Transcript Markers:** Shows child profile, sub-budget,
  `owns`, and on every Steward marker cites `ruleId`, `grantUsed`, `reasonCode`
  and `budgetAfter`.

### Delegation model: (a) vs (b) vs (c)

- **(a) Delegate to a session (`session_id`) with an optional Steward
  (Chosen):** Keeps one stable `session_id` for transcript, worktree, S3
  `session_work`, `peer_watches`, UI and audit while S2 swaps Agents in place.
  Lifts Turn 1's interactive-only restriction so **delegated sessions** may
  attach a Steward (short single-shot managed calls `calls.start`/`review.start`
  keep creation-time Routes `chg-tn61bc`).
- **(b) Delegate a goal to a standalone Steward that spawns/replaces child
  sessions (Rejected):** Introduces a second top-level durable entity with
  duplicate UI, split transcripts, competing S3 work ownership and complex
  deletion/trash semantics during Hub Sunset.
- **Challenge to planner's view of (a):** The planner's view — *(a) as base,
  with (b) simply a Steward carrying higher grants on the same `session_id`* —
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
  forwards `session.child_event` to `steward:<parent>` if attached). Routine
  switches/restarts/rollovers stay silent to Parent (summarized on completion).
- **Single-owner nested supervision & tree-wide budget escrow:** A Steward
  supervises **only its own `session_id`** (no parent Steward mutating a child
  directly; zero synchronous actor calls → zero waiting cycles). Delegation
  depth caps at `0..=3` (§2), and every delegated Steward receives a
  server-enforced `StewardBudget` **escrowed out of** its parent's remaining
  allowance (`max_turns`, `max_auto_switches`, `max_continues`, `max_evals`,
  `deadline_at_ms`, `max_estimated_usd`/`max_tokens`, with unused remainder
  returned on completion) so `sum(spent + reserved) <= Root Budget` across the
  whole tree and counters never reset across switches, restarts or rollovers.

## 5. Existing Mechanisms Disposition & Multi-Vendor Swarm

Steward leaves Matrix with **fewer** overlapping mechanisms, not one more:

| Existing mechanism | Becomes Steward Pack rule? | Target role & relationship | Slice |
| --- | --- | --- | --- |
| **Account holds (`QuotaHolds` / `quota:<account>`)** | No — called peer Pack actor | Authoritative per-account holds (`req-a8k4mg`); ingests normalized failures from all Providers and notifies `capacity` on hold/clear. | Slice 1–2 |
| **Wakeups (`hub_wakeup.rs` → ledger `Wake`)** | No — called ledger primitive | Steward schedules all timers via K1 `wakes` (`matrix.wake`); agent `ScheduleWakeup` stays in `session:<id>` (Stage 7). | Slice 2 / Stage 7 |
| **Completion watches (`peer_watches`, S3 `peer_notices`)** | No — called S3 / Stage 9 primitive | Durable completion transport (`single`/`wave`); delivers into `session:<parent>`. | Prereq S3 |
| **Reminders (`peer_notices.rs` 2m / 15m / 30m)** | **Yes** (`reminders.ts`) | Absorbs hardcoded reminder timers into Wake-driven Tier 2/1/8 rules (`MAX_REMINDERS=3`). | Slice 6 |
| **Goal mode (`delegation_goal.rs`, Codex `_meta.cowboyGoal`)** | **Yes** (`goal_continue.ts`) | Absorbs Codex-only goal loop into provider-agnostic Tier 8 `Continue` rule surviving switches & rollovers; retire `_meta.cowboyGoal`. | Slice 6 |
| **Crash recovery (`crashed_drain`, `failure_hold`, L1/L1b/L2)** | **Split** (`clean_restart.ts`) | Exit proof, `MayHaveSent` and L1/L1b/L2 stay in Rust; clean pre-effect restart (max 2/10m) & crash-loop escalation move into Pack rule. | Slice 6 |
| **Context rollover (`context_rollover.rs`, `session_context_digest.rs`)** | **Split** (`context_health.ts`) | Rust owns digest generation & native reset; Pack decides *when* to request `CompactOrRollover`. | Slice 2/4 (digest), Slice 6 (rule) |
| **Executor contract (`EXECUTOR_CONTRACT_V4`, `owns`, `STATUS`)** | **Enforced by Pack** (`owns_path_drift.ts`, `status_evidence.ts`) | Format unchanged; `session:<id>` reports `changedPaths` & `statusFooter` on `turn_ended`; Pack verifies deterministically in Tier 7. | Slice 6 |
| **Super-agent (`server/superagent/`, `hub_superagent.rs`)** | **Yes — absorbed & retired** (`premature_stop.ts`, `compaction_lost_task.ts`) | Retires dedicated heavy coordinator LLM session (222k tokens/eval); moves bounded evidence checks & `observe`/`coordinate` into Tier 8 Class 3 `steward.model_eval`. | Slice 7 |
| **Swarm (`swarm:<id>` multi-vendor Pack)** | **Compose** (absorbs member watchdog/failover) | `swarm:<id>` owns only board, roster, tasks, sharding & `child_capacity`; each member & coordinator attaches a narrow `steward:<session_id>` (routing member escalations to coordinator via `session:<coord>`). | Slice 6–7 |
| **Automations & Workflows** | No — leave alone | `automation:<id>` triggers/approvals and `workflow:<id>` Python runner stay independent; workflows survive switches as S3 work. | Independent |

## 6. First Case in Detail: Automatic Provider Switching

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

- **Configuration precedence:** Live Service kill switch `sessions.steward_enabled`
  (`src/config.rs`, default `false` during rollout, then `true`) → Owner default
  (`null` = Off) → sparse Folder default (`DefaultKey::StewardProfileId`) →
  per-session (`inherit` | `off` | `sp-…`) + `pinned: bool`. `FailoverConfig`
  fields: `candidates: agent_id[1..=8]`, `capability_floor` (`same_tier`
  default | `allow_one_step_down` | `any_listed`), `trigger` (`on_exhaustion`
  default | `conserve_headroom` 95% fresh-cache-only), `return_policy`
  (`manual` default | `auto_when_recovered`).
- **Capability Bands (1–4) & `select_fallback`:** Derived from decided
  `models/catalog.json` tier (`flagship=4`, `strong=3`, `workhorse=2`,
  `value=1`), else an audited `capability_bands` table in `models/routing.json`
  (`score.ts --audit`; unmapped fails closed under `same_tier`). Filters in
  order: (1) owner/floors/Claude & paid-API opt-in/no silent upgrade into gated
  tiers (`Fable`, `Astra > high`), (2) runtime Machine online + `egress_facts`
  fresh (≤90s) + same `session.machine_id` (until Slice 5) + `retain_split_binding`
  / worktree attestation, (3) `AccountState == Ok` (or different Antigravity
  group), no active hold/open circuit, fresh headroom if `conserve_headroom`,
  (4) `.matrix/risk.toml` trait `avoid` filter + `capability_floor`, then (5)
  `capacity` 60 s lease spreading across eligible candidates (Claude strictly
  capped at 1 concurrent auto-switch). If none qualifies → `ParkedAllExhausted`
  with skip reasons, `earliestResetAtMs`, 1 `Wake` and `WatchAccounts`.
- **OVH Split placement note:** S1/S2 `AdvanceSessionAgent` runs on one runtime
  Machine (`meta.machine_id`). In Slice 3, a Hawk-workspace session running
  `claude-code` Split on `ovh` fails over to another already-installed
  `jsonrpc_v1` Agent on `ovh` (reusing the Hawk keeper via `retain_split_binding`);
  `ovh` Split ↔ `hawk` Colocated handoff is isolated to Slice 5.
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
  `stewardOpId`, `digestBytes`, `budgetAfter`), 100% rollback-safe for S1
  readers. One-click manual **Switch back** and **Pin here** always work.
- **Desktop & Phone UI (description only):** Subtle profile/pin badge on active
  Agent chip when healthy; slim Desktop fallback bar / Phone pill + bottom
  sheet showing active grants, remaining budgets, **[Switch back]**, **[Pin
  here]** and **[Turn off]**; amber `ParkedAllExhausted` banner with skip
  reasons, reset countdown and manual lower-tier options; warning banner on
  `PausedHumanRequired`; expandable `agent_switched` transcript divider. Push
  notifications fire only on park or human-required, never on routine switches.

## 7. Small First Version, Implementation Slices & Extensibility Proof

### Prerequisites against S3, S2 and Hub Sunset

- **Slice 1 needs NONE of S3, S2 or Hub Sunset** and ships directly on `main`
  (`b6a9099b2`).
- **Slice 2 (automatic non-Claude switching via Pack + `capacity` + Hub adapter)
  requires:** **S3 (`chg-0hf36e`)**, **S2 (`chg-y04py9` in-place switch +
  unclaimed-queue retention)**, and **Hub Sunset Stage 1 (`matrix/ledger-volume`:
  Log emptying, `"undeliverable"`, actor-prefix component routing)**. It does
  **NOT** have to wait for Hub Sunset Stage 7/8 because the temporary Hub
  adapter bridges Hub-owned sessions safely via Class 2/3 K2 Effects!
- **Slice 3 (opt-in Claude participation)** additionally requires **Hub Sunset
  Stage 4 (`matrix/claude-safety`)** and **P2/P3 (`chg-qrmhf1`)**.
- **Slice 5 (OVH Split ↔ Hawk/Falcon Colocated)** waits for **Hub Sunset
  Stages 7–8**.

### Ship-alone implementation slices

| Slice | Ships alone & value delivered | Depends on | Files owned |
| --- | --- | --- | --- |
| **Slice 1 — Pack SDK rules, normalized signals, capability bands, Steward Profiles & advisory mode** | **Useful alone on `main`:** builds the `session-steward` TypeScript Pack core (9-tier arbitrator, Case 1 failover rule, `capacity` lease logic, `ActorTestHarness` unit & rollback-compat suite); normalizes Provider error/quota signals (zero new Anthropic traffic); adds audited `capability_bands` to `models/routing.json`; adds person-only Steward Profiles + sparse folder default + session pin; shows one-click **"Recommended switch"** banner in UI. | None (`b6a9099b2`) | `contracts/actor-sdk-v1/steward-pack/**`, `models/routing.json`, `models/scripts/score.ts`, `components/store/src/session_folders/defaults.rs`, `components/store/src/store/preferences/**`, `components/server-accounts/src/server/provider_accounts/controls/**`, `components/server-runtime/src/server/steward/**`, `web/src/steward/**` |
| **Slice 2 — Live `session-steward` + `capacity` Packs, Rust 6-command gate & Hub adapter (non-Claude)** | Deploys `session-steward` and `capacity` Pack components (`workerd`), Rust 6-command gate & `NeverGrantableCeiling` (`components/session-steward-gate`), temporary Hub bridge (`steward_hub_adapter.rs` with Class 2/3 Effects + `session.sync` + `agent_api_operations` reconcile), additive `agent_switched` marker, Turn-0 active-work summary, `ParkedAllExhausted` wake, anti-flapping, delegation sub-budgets and `sessions.steward_enabled` kill switch. Works on both interactive and delegated non-Claude sessions before Stage 7! | Slice 1 + **S3** + **S2** + **Hub Sunset Stage 1** | `contracts/actor-sdk-v1/steward-pack/**`, `components/server-runtime/src/actor_runtime/**` (prefix routing & handlers), `components/server-runtime/src/server/steward/**`, `components/store/src/store/session_agents/advance.rs`, `src/session_context_digest.rs`, `src/config/schema.rs`, `web/src/steward/**`, `web/src/contextBoundaries.ts` |
| **Slice 3 — Opt-in Claude participation + Claude safety gate** | Enables OVH Split Claude sessions to switch away onto already-installed OVH-split `jsonrpc_v1` Agents, and admits explicitly owner-listed Claude Agents under Guard A/B, OVH pin, `capacity` 1-at-a-time cap, zero added Anthropic traffic and never-replay-uncertain rules. | Slice 2 + **Hub Sunset Stage 4** + **P2/P3 (`chg-qrmhf1`)** | `contracts/actor-sdk-v1/steward-pack/rules/claude_guard.ts`, `components/server-runtime/src/server/steward/claude_safety_tests.rs` |
| **Slice 4 — Auto-return, proactive headroom & warm/cold resume** | Pack-only rule addition (`return_policy.ts` dwell/hysteresis + `conserve_headroom` 95% fresh-cache trigger) plus warm-vs-cold retired-agent cache check & intervening delta digest. | Slice 2 (Slice 3 for Claude) | `contracts/actor-sdk-v1/steward-pack/rules/return_policy.ts`, `src/session_context_digest.rs` |
| **Slice 5 — Cross-runtime-Machine handoff & Hub adapter removal** | Switches `steward:<id>` from Hub bridge Effects to direct K1 `Message` to `session:<id>` as Stage 7/8 moves sessions; deletes `steward_hub_adapter.rs` in Stage 11; adds OVH Split ↔ Hawk/Falcon Colocated placement handoff. | Slice 3 + **Hub Sunset Stages 7–8** (adapter delete in 11) | `components/wire/src/machine_protocol/session_agents.rs`, `components/machine/src/machine_broker/session_agents.rs`, `src/remote_runtime/session_agent_advance.rs`, `contracts/actor-sdk-v1/steward-pack/**` |
| **Slice 6 — Deterministic Pack care rules (zero Controller restart!)** | Ships `clean_restart.ts`, `context_health.ts`, `goal_continue.ts` (retiring Codex `_meta.cowboyGoal`), `owns_path_drift.ts`, `status_evidence.ts` and `reminders.ts` (absorbing 2m/15m/30m timers) via Blue/Green Pack upgrade, using the exact same 6 Rust commands. | Slice 2 (plus `changedPaths`/`statusFooter` fields on `turn_ended`) | `contracts/actor-sdk-v1/steward-pack/rules/**` |
| **Slice 7 — Class 3 `steward.model_eval` Effect & `superagent` retirement** | Registers `("session-steward", "steward.model_eval")` (`sends_prompt() == true`, Class 3, 30 s spacing, non-Claude tool-less) once in Rust, then ships `premature_stop.ts` and `compaction_lost_task.ts` in the Pack and retires `server/superagent/` + `hub_superagent.rs`. | Slice 6 | `components/server-runtime/src/server/steward/model_eval.rs`, `contracts/actor-sdk-v1/steward-pack/rules/{premature_stop,compaction_lost_task}.ts`, removal of `server/superagent/**` |

### Proof of extensibility: two later cases of different kinds (zero core / session-command changes)

1. **Later Case A — Deterministic Tier 7 Pack Rule: `Delegation::OwnsPathDrift`
   (`owns_path_drift.ts`):**
   - Deployed via **Blue/Green Pack swap with zero Controller restart**.
   - Reads `mirror.changedPaths` and `policy.delegationOwnsGlobs` on
     `session.turn_ended`. Stores its nudge count under `cases["owns_path_drift"]`.
   - First hit proposes existing closed command `Continue` naming out-of-scope
     paths; second hit proposes `ParkSession(human_required)` +
     `RecordEscalation(parent, "owns_drift", paths)`.
   - Zero changes to `session:<id>` commands, `capacity`, `driver.rs` or
     `scheduler.rs`.
2. **Later Case B — Model-Assisted Tier 8 Pack Rule: `Behaviour::PrematureStop`
   (`premature_stop.ts`):**
   - Deployed via **Blue/Green Pack swap** once the single shared
     `steward.model_eval` handler exists in Slice 7.
   - Checks `stopReason == EndTurn`, Tiers 0–7 clear, `evalsUsed < maxEvals`;
     reserves Class 3 effect `steward.model_eval` with bounded opening-goal +
     last-reply packet (≤ 12 KiB) and arms a 360 s guard `Wake`.
   - On `matrix.effect`: if `outcome == "unknown" | "not_applied"` (e.g. 0
     quota) → closes safely with no-op; if `applied` + `incomplete_scope` →
     emits `RecordEscalation` (`observe`) or capped `Continue` (`coordinate`).
   - Zero changes to `session:<id>`, safety ceilings, Claude guards or
     anti-flapping core.

## Delta

### ADDED req-ap5w01: Session Steward runs as a per-session TypeScript Pack actor separated from Rust session facts

Optional session supervision runs as a per-session TypeScript Pack actor
(`steward:<session_id>`, component `session-steward`, lazy-created only when
Steward is attached) separate from the Rust `session:<id>` actor, adding zero
fields to `HubInner` and zero legacy main-Store tables. `session:<id>` owns all
session facts and exposes a small, closed 6-command Rust interface
(`SwitchAgent`, `Continue`, `CompactOrRollover`, `RestartWorker`, `ParkSession`,
`RecordEscalation`); `steward:<session_id>` holds only policy state, open
cases, timers, budgets and recent decisions, and never touches workers,
Machines or stores directly. All Pack code is stateless across turns inside the
shared `workerd` V8 isolate; a missing, stopped or parked Pack leaves
`session:<id>` behaving unchanged.

- Verified-by: manual:planned for Slice 1/2 — Pack statelessness lint/test, Blue/Green Pack swap without Controller restart, and degraded-Pack tests proving `session:<id>` operates identically when `session-steward` is stopped or parked

### ADDED req-ap5w02: Deterministic rules decide Tiers 0–7 at zero quota; Model Evaluator is a Class 3 host-paced Effect

All Tiers 0–7 decisions (safety stops, host/placement floors, human waits,
dormancy, capacity switching, clean restarts, context health, budgets and
deterministic verification) consume zero LLM tokens and operate when every
model is out of quota. Optional Tier 8 model evaluation runs solely as a
registered host Effect (`steward.model_eval`) with `sends_prompt() == true`,
enforced by `scheduler.rs` as Class 3 (`Unverifiable`), 1-at-a-time, 30 s
spaced, non-Claude, tool-less and capped. `not_applied`, `unknown` or timeout
outcomes settle safely without retry and never block Tiers 0–7.

- Verified-by: manual:planned for Slice 1/2/7 — zero-quota all-exhausted tests, `scheduler.rs` Class 3 / 30 s spacing tests, and `unknown`/`not_applied` safe-fallback tests

### ADDED req-ap5w03: Multi-session failover spreads across targets via a singleton capacity actor

Account holds from `quota:<account>` notify a lightweight singleton `capacity`
actor rather than fanning out to all sessions. Before issuing `SwitchAgent`,
`steward:<session_id>` requests a short-lived (60 s) `SwitchLease` from
`capacity` over its locally floor-filtered shortlist; `capacity` spreads
concurrent sessions across eligible targets, enforces soft load caps and a
strict 1-at-a-time concurrency ceiling for opt-in Claude targets, tracks only
currently-parked watchers and releases recovery wakes in staggered batches.

- Verified-by: manual:planned for Slice 1/2 — concurrent 16-session exhaustion simulation in `ActorTestHarness` proving even target spread, lease expiry recovery without slot leaks, Claude 1-at-a-time enforcement and staggered recovery wakes

### ADDED req-ap5w04: Temporary Hub adapter bridges Hub-owned sessions safely across two databases until Stage 7/8

Before `session:<id>` moves to the ledger (Stage 7 non-Claude, Stage 8 Claude),
a temporary Hub adapter posts revision-tagged events to `steward:<session_id>`
asynchronously without delaying dispatch, and receives outbound Steward
commands through K2 Effects (`steward.hub_command` Class 2, `steward.hub_continue`
Class 3) so no premature `session:<id>` actor row is created. Startup, recovery
and revision-gap resynchronization send full `session.sync` snapshots; Hub
command execution records receipts in `agent_api_operations` inside the same
main-Store transaction so K2 `reconcile()` settles lost replies without
repeating any action. The adapter is deleted in Stage 11.

- Verified-by: manual:planned for Slice 2/5 — two-database crash-injection tests killing Controller before/after Hub commit and before/after K2 settlement, plus Hub↔Actor move tests in both directions

### ADDED req-ap5w05: Revision checks, lifecycle fencing and additive Pack schemas keep open cases safe across reordering and rollbacks

Every session event and command carries `(ownerGen, sessionRev)` and a stable
`cmdOpId`. `steward:<id>` ignores older revisions and deduplicates repeats;
`session:<id>` rejects mismatched revisions as `stale` without burning Steward
budgets or anti-flap counts. Open cases survive Hub↔Actor moves cleanly, stay
on the parent across `Fork`, reset cleanly on `Clear`, pause on `Trash` and
tombstone together with `session:<id>` (including in the external deleted-actor
journal) on permanent `Delete`. Pack state uses additive `schemaVersion` with
rule-namespaced `cases[ruleId]` so Blue/Green upgrades and LKG rollbacks never
drop open cases or trigger `MAX_ATTEMPTS = 10` delivery parking.

- Verified-by: manual:planned for Slice 1/2 — out-of-order/duplicate delivery tests, stale-revision tests, Fork/Clear/Trash/Delete/Move lifecycle tests, and Pack N+1 → Pack N rollback serialization tests

### ADDED req-ap5w06: Owner grants are person-only, strictly scoped and enforced in Rust under NeverGrantableCeiling

Steward Profiles (`sp-<6-char>`) are person-only to create, edit or delete on
both HTTP and MCP (`owner_only_preference`, `req-a8k4mc`), defaulting to Off
globally, per folder (`DefaultKey::StewardProfileId`) and per session. Rust
`session:<id>` and `scheduler.rs` enforce the intersection of owner effective
policy, the 6 typed `StewardGrants`, parent sub-budget and compiled
`NeverGrantableCeiling` (never approving permissions, spending unlisted money,
logging in, pushing/merging/deploying/publishing, widening access/floors,
replaying uncertain effects or deleting resources). AI agents over MCP may only
read, narrow their own session or attach an owner-approved delegable profile.

- Verified-by: manual:planned for Slice 1/2 — HTTP/MCP caller-matrix tests, hostile-Pack tests proving Rust rejects forbidden commands regardless of Pack output, and live `sessions.steward_enabled` kill-switch tests

### ADDED req-ap5w07: Delegation keeps session_id as one stable identity with routed reports and monotonic sub-budgets

Delegated sessions may attach an optional `steward:<session_id>` on their
stable `session_id` (single-shot managed calls keep creation-time Routes).
Owner-only faults route directly to the Owner; task-level outcomes, budget/
failover exhaustion and unresolved `owns` drift route to `session:<parent>`
(which forwards `session.child_event` to `steward:<parent>` if attached),
preventing dropped reports when a parent has no Steward and preventing waiting
cycles. Each Steward supervises only its own session under a monotonic
`StewardBudget` (`<=` parent's remaining budget) that never resets across
switches, restarts or rollovers.

- Verified-by: manual:planned for Slice 2/6 — parent+child Steward isolation tests, parent-without-Steward escalation tests, two-channel report-routing tests and monotonic budget tests

### ADDED req-ap5w08: Claude accounts remain protected and strictly opt-in

Official Claude (`claude-code`, `matrix-pi-anthropic`) is never selected as an
automatic switch target unless explicitly listed by the owner in the profile,
is never used for `steward.model_eval`, and always passes Guard A AND Guard B
(`req-v2f001`), OVH host pin, `NoInet6Sockets`, `StaticIpv4`,
`NativePassthrough`, `NativeOwned` (`req-v2a102`, `req-ev1a05`, `req-hs7a06`)
and `capacity`'s 1-at-a-time auto-switch cap. Steward emits zero added
Anthropic polls, probes or keepalives, holds Claude rate limits account-wide
and never replays an uncertain Claude prompt. Paid API-key Agents likewise
require explicit listing and warning chips.

- Verified-by: manual:planned for Slice 1/3 — fake-OVH Claude safety suite asserting unchanged `PassthroughBaseline`, OVH desired set, zero extra Anthropic traffic and refusal of unlisted Claude/paid-API targets

### ADDED req-ap5w09: Structured signal normalization and capability-similar selection enforce floors and fail closed

Signals across all 11 Providers, Machine host resources, `child_capacity`, S3
`session_work` and `account_controls` normalize into closed typed events.
Fallback selection filters owner-listed Agents through safety/placement/split
floors, health/holds/circuit breakers, trait `avoid` facts and versioned
Capability Bands (1–4 from `models/catalog.json` or audited
`models/routing.json`), refusing silent upgrades into gated tiers. When no
candidate qualifies, Steward parks in `ParkedAllExhausted` with per-candidate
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

### ADDED req-ap5w11: Steward consolidates partial supervisors, composes with multi-vendor Swarm and exposes clear UI

Steward calls `QuotaHolds`, ledger `Wake`, S2 `AdvanceSessionAgent`,
`context_rollover`, S3 `peer_watches`/`peer_notices` and Rust crash fences,
leaves `automations`/`workflows`/`EXECUTOR_CONTRACT_V4` intact, absorbs
Codex-only `delegation_goal`, `superagent` and 2m/15m/30m reminder timers as
Pack rules, and composes cleanly with future multi-vendor `swarm:<id>`. Desktop
and mobile UI expose Steward grants, budgets, fallback controls, skip reasons
and expandable audit markers, pushing alerts only on park or human-required.

- Verified-by: manual:planned for Slice 1/2/6/7 — UI component tests, retirement checks removing absorbed loops, and multi-vendor Swarm composition tests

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

- Verified-by: manual:planned for Slice 2/6 — depth-3 anti-amplification tests, tree-budget escrow & remainder-return tests, 8-branch shared-cause coalescing tests, parent-lifecycle & orphan freeze-and-adopt tests, and sidebar-detach invariance tests

## Verification

### Planned stage 2 verification suite

1. **TypeScript Pack suite (`bun test contracts/actor-sdk-v1/steward-pack/`):**
   all 33 catalogue decision paths, 9-tier precedence conflicts, Pack
   statelessness check, Pack N+1 → Pack N rollback serialization compatibility,
   16-session `capacity` spreading & lease expiry, out-of-order/duplicate/stale
   revisions, Fork/Clear/Trash/Delete/Move transitions, and zero-quota parking.
2. **Hostile-Pack & Rust safety-gate tests:** craft a mock Pack proposing
   unlisted targets, Claude without opt-in, permission approvals, mid-turn
   switches, uncertain-effect replays and Class 1 prompt effects; assert Rust
   `session:<id>` and `scheduler.rs` refuse every single one.
3. **CP1–CP10 & two-database Hub-adapter crash tests:** kill/restart Controller
   at every crash point in §1.8 (both Hub-adapter mode and post-Stage 7 actor
   mode) with active S3 work, queued prompts, notices and drafts; assert zero
   dropped/duplicated prompts or notices, single `agent_switched` marker and
   idempotent `reconcile()` via `agent_api_operations`.
4. **Supervisor-tree tests:** depth-3 anti-amplification (verifying parent
   Steward never retries an exhausted child fault), `TreeBudget` escrow and
   unused-remainder return, 8-branch shared-cause account exhaustion coalescing
   to 1 Owner push + staggered wakeups, parent Switch/Park/Replace/Stop/Clear/
   Trash/Delete child behaviour, orphan worktree freeze-and-adopt to Owner, and
   sidebar-detach invariance (`src/core/session_parent.rs`).
5. **Provider fixtures, Claude safety gate & UI/audit checks:** recorded 11-Provider
   fixtures, fake-OVH Claude check (`PassthroughBaseline`, OVH desired set,
   zero added traffic, 1-at-a-time cap), `score.ts --audit`, Desktop/Phone UI
   tests and `just check-compact`.

- Verified-by: check:docs-index-check
- Verified-by: manual:stage 1 research & specification verified with `vasco spec check --base=origin/main --strict` (zero errors, zero new warnings), `vasco spec check-diff origin/main..HEAD` and `just docs-index-check`

## Open Questions

### Technical questions for the second model

1. **T1 — Hosting `capacity` in `quota-hold` vs its own Pack component:**
   Should the singleton `capacity` actor live inside the existing `quota-hold`
   Pack component (same `workerd` process as `quota:<account>`, zero extra
   memory slot, direct cross-actor message routing) or in its own `capacity`
   component (or inside `session-steward`)?
   *Recommendation:* Host `capacity` inside the **`quota-hold` component** so
   account holds and capacity leases deploy and version together with zero
   extra `workerd` process.
2. **T2 — Actor-prefix → component routing in Stage 1 (`delivery.rs:152-158`):**
   Currently `due_deliveries` assigns a newly messaged actor the *sender's*
   component (`sc.component`). Should Hub Sunset Stage 1 add a static
   prefix-to-component map in `ActorRuntimeHost` (`steward:*` → `session-steward`,
   `quota:*` / `capacity` → `quota-hold`, `session:*` → `session`) alongside
   explicit `steward.attach` creation?
   *Recommendation:* **Yes** — eliminates cross-component misbinding bugs
   permanently for all Packs (`swarm:*`, `workflow:*`, `steward:*`, `capacity`).
3. **T3 — Pre-Stage 7 Hub bridge Effects (`steward.hub_command` / `steward.hub_continue`):**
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
7. **T7 — `steward:<id>` deletion on permanent purge:**
   Should `library` add `steward:<id>` directly to the terminal deletion list
   beside `session:<id>` (including in the external deleted-actor journal), or
   let `steward:<id>` self-retire on `"undeliverable"`?
   *Recommendation:* **Both** — `library` tombstones `steward:<id>` with
   `session:<id>` so restore cannot resurrect it (`req-hs7a09`), and
   `"undeliverable"` handles any race cleanly.
8. **T8 — `owns` path-drift check frequency (Slice 6):**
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

### Product choices for the owner

1. **P1 — Product name:** **Session Steward** (UI: **Steward**, **Steward
   Profile**, actor `steward:<session_id>`), **Care Policy**, **Warden**, or
   **Failover Profile**?
   *Recommendation:* **Session Steward** (UI: **Steward**).
2. **P2 — Default state:** **Off by default** until assigned at owner, folder
   or session level, or auto-enable a default non-Claude profile?
   *Recommendation:* **Off by default**.
3. **P3 — Delegation identity:** Confirm **(a)** (`session_id` as one stable
   identity with optional `steward:<session_id>`, escalating host/worktree
   replacement to `session:<parent>`) rather than a separate top-level Goal
   Supervisor entity?
   *Recommendation:* **(a)**.
4. **P4 — Claude participation (Fixed Rule 1):** (a) Auto-switch *away* from
   Claude on exhaustion? *Rec:* **Yes** (Slice 3). (b) Auto-switch *onto*
   Claude only when explicitly listed with warning chip, 1-at-a-time `capacity`
   cap, and `allow_for_delegated_children` off by default? *Rec:* **Opt-in only**.
5. **P5 — Paid API keys:** Require explicit warning chip and default
   `allow_for_delegated_children: false` when adding `billing == "api"` Agents?
   *Recommendation:* **Yes**.
6. **P6 — Default `capability_floor` and `return_policy`:** Default to
   **`same_tier`** and **`manual`** return?
   *Recommendation:* **Yes** (protects quality and warm prompt caches).
7. **P7 — Tier 8 Model Evaluator default mode (Slice 7):** Default semantic
   behaviour rules to **`observe`** (escalate/flag only) with **`coordinate`**
   (bounded `Continue`) opt-in?
   *Recommendation:* **Yes** (and zero model calls in Slices 1–6).
8. **P8 — First Slice 6 Pack rule after quota switching:** Clean-crash restart,
   context rollover, cross-Provider goal continuation, or `owns`/evidence
   verification?
   *Recommendation:* **`owns`/evidence verification + cross-Provider goal
   continuation** first.
9. **P9 — Opt-in fail-fast wave pause (`one_for_all` for delegated waves):**
   Should tightly coupled delegated waves expose an opt-in
   `pause_siblings_on_terminal_failure` flag (pausing new turns on remaining
   wave siblings without deleting worktrees when one critical task blocks), or
   leave all sibling waves `one_for_one` until Swarm/Workflow DAGs land?
   *Recommendation:* Keep **`one_for_one` only in Slices 1–2**, and expose
   opt-in fail-fast wave pause in `swarm:<id>` / `workflow:<id>` (and S3 wave
   notices) once multi-vendor Swarm lands.
