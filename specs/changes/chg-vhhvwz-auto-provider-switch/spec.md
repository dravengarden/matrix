# General optional session Supervisor and automatic provider switching

## Context & Decision

Matrix sessions run long-lived coding and delegation tasks across multiple
Providers, Accounts, Machines and worktrees. Today, recovery and follow-through
are split across overlapping mechanisms while quota exhaustion parks the queue
and forces starting a new session.

This specification defines **Supervisor** — an optional, general policy actor
per supervised session (**component:** `session-supervisor`, **actor:**
`supervisor:<session_id>`, UI: **Supervisor** / **Supervisor Profile** `sp-…`,
no aliases) — with **automatic Provider switching** as its primary product
capability. Wherever text could confuse it with Matrix's existing worker
lifetime component (`src/supervisor.rs`, `docs/architecture/03-supervisor.md`),
this spec writes **process supervisor**.

**Core architecture:**
- **Split ownership:** Each opted-in session gets one lazy TypeScript Pack
  actor (`supervisor:<session_id>`, sharing one stateless `workerd` pool per
  Home). Rust `session:<id>` owns all session facts, dormancy, transcript,
  work leases, hard budgets, attempt counters and execution. A missing, stopped
  or parked Pack leaves `session:<id>` behaving identically to today.
- **One Rust admission gate (no second capacity scheduler):** Fair waiting,
  spacing, headroom checks, whole-account holds and atomic switch reservations
  live in the Rust Account/Quota domain (`AccountSwitchGate` in
  `provider_accounts/controls` + `native_admission.rs`). The Pack asks and
  proposes; Rust enforces every limit.
- **No Hub command path:** While a session is still Hub-owned (pre-Stage 7 for
  non-Claude, pre-Stage 8 for Claude), `supervisor:<session_id>` only observes
  it **one way** via rebuildable snapshots, emitting `Suggest` and at most one
  owner notification (`EscalateOnce`). Zero commands go into the Hub and there
  is no two-database commit protocol. Automatic switching activates once the
  session moves to `session:<id>` on the ledger (Stage 7 non-Claude; Stage 8
  Claude after Stage 4 safety checks).
- **Delegation & supervision tree:** Delegation keeps `session_id` as the
  stable identity (with optional `supervisor:<session_id>`). Always-on Layer 1
  **process supervision** stays in Rust Core; optional Layer 2 task supervision
  forms a tree rooted at the Owner along authenticated work-ownership links
  (never mutable sidebar links or forks). Default strategy is `one_for_one`
  (no automatic sibling restart); depth caps at `0..=2` delegation edges; a
  Rust root-work budget prevents multi-level retry amplification.
- **Shortest safe path & prerequisite:** Automatic switching starts with
  **owner-interactive sessions** on Codex/DeepSeek/opted-in Matrix-Pi (Slice 2:
  S2 queued-prompt advance + Stage 7), then **into and out of OVH
  `claude-code`** (Slice 3: `matrix/claude-account-hold` prerequisite + Stage 4
  Claude check + Stage 8). Delegated-child switching requires a separate
  contract update (`chg-dn35k8`, `chg-y04py9` Invariant 3).
- **Optional plain-API adviser:** DeepSeek (`deepseek-flash`) is an optional,
  off-by-default Class 3 adviser with a closed schema and structured-facts-only
  default input, never needed for switching, holds or notifications.

Background evidence, live Hawk counts, external citations and cost math live in
[appendix.md](appendix.md).

## Core Invariants

1. **Rust authority ceiling (`NeverGrantableCeiling`):** Hard budgets, used
   attempts, cooldowns, grants, floors and consumed `action_id` receipts live
   in Rust (`session:<id>` / root work / `AccountSwitchGate`), never in Pack
   state. No Pack, MCP caller or model output may approve permissions/
   elicitations/`docs.present`, sign in or refresh OAuth, spend unlisted money,
   pick unlisted/gated tiers (`Fable`, `Astra > high`), push/merge/deploy/
   publish, widen tools/MCP/sandbox/`owns`/floors, replay uncertain effects,
   bypass `Blocked`/`PolicyViolation`/`Pinned`/`Off` or delete resources.
2. **At-most-once & dormancy:** `RequestAdvance`, `RequestRollover` and
   `RequestFollowUp` are admitted only when Rust confirms dormancy and zero
   uncertain effects (`MayHaveSent`, `AbandonedUnknown`, `session_delivery_hold`,
   trailing native `Busy -> Running`). No prompt or notice is lost or repeated.
3. **Zero-quota & degraded-Pack resilience:** All deterministic switching,
   holds, parking, wakes and `EscalateOnce` notifications consume zero LLM
   tokens and run identically when every model is out of quota or when the
   adviser is disabled/down.
4. **No loops, no flapping, full owner control:** Rust caps switches per
   session (max 3/30 m, 5/2 h) and per root work (max 1 automatic fix per
   cause, max 2/10 m, max 3 cumulative without fresh mandate). Every switch
   appends an S1-compatible `agent_switched` marker; owner can Pin, Switch Back
   or disable globally (`sessions.supervisor_enabled`), per folder
   (`DefaultKey::SupervisorProfileId`) or per session.
5. **Contract boundaries:** Antigravity stays bound by `req-zvd62w` (no
   automatic quota switching/account fallback) and `req-9d9b13` (no automatic
   continuation loops) unless explicitly amended by the owner. Provider safety
   flags and refusals (`docs/claude-refusals.md`) are permanently never retried
   or moved to another Provider.
6. **No new legacy Hub state:** All Supervisor state lives in `home.sqlite3`
   actors (`supervisor:<session_id>`). Zero new fields in `HubInner` and zero
   new legacy main-Store tables.

## Claude Account Protection & Strict Admission (`C1`–`C10`)

Preventing a Claude account ban ranks **strictly above availability, speed and
convenience**, while allowing owner-listed OVH `claude-code` as an automatic
switch target (inbound and outbound) once Hub Sunset Stage 4 passes.
**Prerequisite:** branch `matrix/claude-account-hold` fixes `turn_end_listener`
so rejected Claude logins hold the account; this spec consumes that hold
rather than redesigning it. Numeric pacing and headroom bounds below are
explicit `[ASSUMPTION]`s calibrated to Hawk's single-owner cadence (5.7–14
turns/h, p50 3 active sessions, existing 5-min usage collector); Matrix never
uses stealth, spoofing, IP/account rotation or detection-avoidance tricks.

| ID | Rust Enforcer | Hard Invariant | Fake-Only Test (Zero Live Anthropic Traffic) |
| --- | --- | --- | --- |
| **C1** | `PassthroughBaseline`, `native_admission.rs`, `AccountSwitchGate` | **Existing OVH `claude-code` path only; zero fallback route:** Target ONLY `claude-code` on OVH using the session's selected or owner-listed Claude account, with byte-identical worker, launch, credentials, `NoInet6Sockets`, `StaticIpv4`, `NativePassthrough`, `NativeOwned` and identity (`req-ev1a05`, `req-hs7a06`). OVH offline or `egress_facts > 90 s` → skip Claude with zero alternate route. | `claude_c1_ovh_path_and_baseline_only`: diff `EnsureSession` wire frame, env, args, credentials ref and egress flags vs hand-started fake OVH session → byte-identical; fake OVH offline or non-OVH route → `refused(claude_ovh_required)`, 0 frames. |
| **C2** | `session:<id>`, `native_admission.rs`, `scheduler.rs` | **Exact-once owner waiting prompt only; zero probes or uncertain resends:** Send ONLY the session's own waiting prompt + locally built Turn-0 digest, once, and ONLY when proven unsent (`not_dispatched`/pre-dispatch). Zero probes, warm-ups or resends of `MayHaveSent`/`AbandonedUnknown`/`session_delivery_hold`/trailing `Busy -> Running`. | `claude_c2_exact_once_waiting_prompt_no_probes_or_uncertain_resend`: pre-dispatch Codex failure switches into fake Claude and delivers prompt once; post-`reserve_for_write` disconnect, trailing `Busy -> Running` and probe all refused with 0 frames. |
| **C3** | `AccountSwitchGate` (`provider_accounts/controls` + `native_admission.rs`) | **One shared per-account Rust gate, unchanged concurrency, 1-at-a-time spaced inbound & fair FIFO queue (zero waves):** Covers both default and named bindings of the same Claude account (`controls.rs:governed`). Existing concurrency/resource limits never increase (never defaulting to unbounded `Concurrent`). Multi-session failovers, resets, restarts and hold releases wait in **one fair FIFO queue**, admit **1 at a time**, spaced **≥ 60 s**, capped at **≤ 6/rolling 60 m** and **≤ 20/24 h**, after a **≥ 60 s quiet window** on restart/reset/hold-release (`[ASSUMPTION]`). | `claude_c3_shared_gate_fifo_pacing_and_no_waves`: 12 fake Codex sessions fail simultaneously + simulate reset, Controller restart and hold release → strict FIFO order, concurrency ≤ baseline cap, 0 switches in 60 s quiet window, ≥ 60 s spacing, 7th switch in 1 h waits cleanly. |
| **C4** | `provider_account_controls`, `matrix/claude-account-hold`, `AccountSwitchGate` | **Whole-account person-only hold on high-risk signals vs ordinary quota skip:** Any hold, auth/credential rejection, repeated 401/403, verification/location, suspension/policy notice, anomalous 429 (`< 50%` fresh usage or missing `resetsAt`), or ≥ 2 cross-session safety refusals in 1 h locks the **entire Claude account** (`stops_units` for `NeedsAttention`/`Suspended`/`Blocked`), blocks all automatic switches into that account with 0 retries/probes, and lets **only a person** release it. Ordinary `RateLimited(resetsAt)` simply skips Claude. | `claude_c4_high_risk_whole_account_person_only_hold_vs_ordinary_quota`: 4 fake sessions on 1 account; inject each high-risk signal → whole account held, inbound switches refused, 0 retries/probes, non-human release refused; ordinary `RateLimited(resetsAt)` skips without permanent lock. |
| **C5** | `AccountSwitchGate`, cached `claude-code` usage collector | **Headroom reserve & fresh-collector-only gate (zero extra polls):** Automatic inbound switch requires cached collector snapshot present, `!stale`, **≤ 10 min old** (2× existing 5-min poll), with **`five_hour ≤ 75%`** (≥ 25% owner reserve) and **`seven_day` / scoped model `≤ 80%`** (≥ 20% weekly reserve) (`[ASSUMPTION]`). Stale/missing usage → skip Claude, **0** extra usage queries. | `claude_c5_headroom_reserve_and_zero_extra_usage_polls`: test 76% 5h, 81% 7d, 11 m age, `stale: true`, missing snapshot → all skipped with **0** extra collector calls; fresh 74%/79% → admitted. |
| **C6** | `session:<id>`, `AccountSwitchGate` | **Zero Claude-to-Claude account rotation:** Permanently reject automatic `RequestAdvance` from one Claude account to another Claude account to evade a limit, hold, verification or refusal. | `claude_c6_forbids_claude_account_rotation`: two fake Claude accounts (`claude-a` exhausted/held, `claude-b` 20% used) both listed → `refused(claude_rotation_forbidden)`, 0 frames. |
| **C7** | `session:<id>`, `session_context_digest.rs`, `AccountSwitchGate` | **Dormant outbound switch-away sends 0 bytes to Claude:** Moving waiting work away from an ordinarily exhausted Claude session requires confirmed dormancy (running turn or trailing `Busy -> Running` untouched), non-Anthropic target (`vendor != "anthropic"`, respecting `req-zvd62w`), zero refusal hold (`C8`), and a local Rust digest with zero closing/summary/compaction RPC to Claude. | `claude_c7_outbound_switch_away_zero_claude_traffic`: 1 running + 1 dormant fake Claude session on exhausted account → running untouched until `EndTurn`; dormant moves to fake Codex via local digest with **0 bytes / 0 RPCs** on fake Anthropic transport. |
| **C8** | `session:<id>`, `AccountSwitchGate` | **Safety refusals never retry and never move across Providers:** On `StopReason::Refusal` or provider safety flag, keep session hold across trailing `Busy -> Running`/idle/reconnect, forbid retries or cross-Provider move, and escalate ≥ 2 refused sessions on same account in 1 h to whole-account `NeedsAttention` (`C4`). | `claude_c8_safety_refusal_never_retries_or_moves`: inject `StopReason::Refusal` + trailing `Busy -> Running` + idle + reconnect → queue stays held, `RequestFollowUp`/`RequestAdvance(codex)` refused, 2nd refused session in 1 h locks whole account. |
| **C9** | `session:<id>`, `scheduler.rs`, `AccountSwitchGate` | **Supervisor-written prompts, retries and adviser calls stay OFF on Claude:** Reject every Supervisor-originated `RequestFollowUp`, `RequestRollover`, worker restart and `supervisor.model_eval` targeting a Claude session; audit active ACP v2 paths so Supervisor never stacks on hidden retries. | `claude_c9_forbids_supervisor_generated_prompts_and_retries`: hostile Pack emits `RequestFollowUp`, `RequestRollover`, restart and `supervisor.model_eval` on fake Claude → all refused, 0 frames. |
| **C10** | `session:<id>`, `src/config.rs`, `AccountSwitchGate` | **Migration gate, kill switch & fail-closed Pack boundary:** Automatic Claude switching stays off behind `sessions.supervisor_claude_switch_enabled = false` until Stage 4 (`matrix/claude-safety`) passes. `sessions.supervisor_enabled = false`, `AccountState::Blocked`, crashed Pack or malformed JSON fails closed to manual Claude. | `claude_c10_migration_gate_kill_switch_and_faulty_pack_fail_closed`: flag off blocks auto Claude switches; kill switch off + crashed fake `workerd` + garbage JSON → 0 mutations, 0 Anthropic frames. |

## Actor Message, Command & Consistency Contract

No new Actor ABI primitives; reuses `Actor`, `Log`, `Message`, `Wake`, `Effect`
and `Object` (`chg-zvd8v2`), and `observability/signal-codes.toml` (`req-fs2rgm`)
for registered signal codes.

| Payload / Effect | Direction | Key Fields & Semantics |
| --- | --- | --- |
| `supervisor.attach` / `supervisor.config` | Owner ingress → `supervisor:<id>` | `profileId`, `profileRev`, `policyRef`, `ownerGen`, `snapshot` (lazy-creates actor on `session-supervisor`; Off sessions create zero rows) |
| `SupervisionSnapshot` | Hub observer (pre-Stage 7) or `session:<id>` → `supervisor:<id>` | Authoritative finite projection: `sessionRef { homeEpoch, sessionId, incarnation, ownerGen, clearGen, agentNo }`, `revisions { sessionRev, accountControlRev, grantRev }`, `workSummary`, `blockers`, `eligibleCandidates` (pre-filtered by Rust) |
| `FactsChanged` | `session:<id>` / Hub observer → `supervisor:<id>` | `source`, `sourceRev`, `causeId`, `signalCode`, `certainty`, `deliveryState`, `evidenceRefs` (wraps registered `observability/signal-codes.toml` code; never prompts/files/secrets) |
| `matrix.wake` | Ledger `Wake` → `supervisor:<id>` | `caseId`, `caseGen`, `dueAt` (internal policy timer only; never implicit `ScheduleWakeup`) |
| `InterventionRequested` | `supervisor:<id>` → `session:<id>` (post-Stage 7/8) or Notification producer (Slice 1) | `actionId`, `caseId`, `expectedFacts` (`incarnation`, `ownerGen`, `clearGen`, `agentNo`, `accountControlRev`, `grantRev`, `workStepId`), `grantRef`, `action` |
| `InterventionDisposition` | `session:<id>` → `supervisor:<id>` | `actionId`, `status` (`accepted` \| `refused` \| `stale`), `reasonCode`, `receiptRef`, `currentFacts` |
| `InterventionOutcome` | `session:<id>` → `supervisor:<id>` | `actionId`, `outcome` (`applied` \| `not_applied` \| `partial` \| `unknown`), `evidenceRef` |
| `WorkReported` | Child work owner → `session:<parent>` | `rootWorkId`, `workId`, `attempt`, `outcome`, `evidenceRef`, `noticeId` (always lands on `session:<parent>`, which projects to `supervisor:<parent>` if attached) |
| `supervisor.model_eval` | `supervisor:<id>` → Rust K2 `scheduler.rs` (`matrix.effect`) | Optional Class 3 `Unverifiable` (`sends_prompt() == true`, 30 s spaced, 0 K2 retries after `MayHaveSent`, 10 s HTTP timeout, 1 attempt). Input: structured facts only by default (≤ 4 KiB; redacted tail opt-in only after A/B). Output: closed `JudgeOutputV1` (`done` \| `waiting` \| `possibly_unfinished` \| `unknown`, `evidence_ids`, `reason_code`, `confidence`). Advice only; Core checks every action. |

**Closed action set emitted by `supervisor:<session_id>` (6 actions; `Noop`/`Wait` are internal):**

| Action | Allowed Phase | Rust Preconditions & Effect |
| --- | --- | --- |
| `Suggest` | Slice 1+ | Read-only UI card/chip (reason, reset time, eligible candidates, cold-cache cost note). Zero provider traffic. |
| `EscalateOnce` | Slice 1+ | Writes one deduplicated owner intent in existing `notification_intents` (`(owner, root_work, cause_id, decision)`); re-verifies live state before push; coalesces shared account/Machine outages to 1 owner alert per cause epoch. |
| `RequestAdvance` | Slice 2+ (non-Claude), Slice 3+ (OVH Claude) | Dormant, zero uncertain effects, `switch_agents` grant, candidate approved by Rust resolver + `AccountSwitchGate` (fair FIFO + headroom for Claude), S2 `AdvanceSessionAgent` retaining unclaimed queue & S3 work + ≤ 10 KiB local Turn-0 digest (`session_context_digest.rs`). |
| `RequestFollowUp` | Slice 4+ (non-Claude, non-Antigravity) | Idle `EndTurn`, verified unmet acceptance evidence or goal contract, within Rust root budget, Class 3 prompt spacing (`C9` & `req-9d9b13` forbid on Claude/Antigravity). |
| `RequestRollover` | Slice 4+ (non-Claude) | Dormant, `provider-context-limit` or cold cache, `rollover_on_context` grant (`C9` forbids on Claude). |
| `RequestPause` | Slice 2+ | Always narrowing: pauses auto-drain, parks with `all_exhausted` or `human_required` banner and 1 durable `Wake` if reset is known. |

**Consistency, lifecycle & Pack upgrades:**
- **Causal action identity:** `actionId = hash(homeEpoch, incarnation, rootWorkId, causeId, stepId, slot)` with canonical payload digest, separate from K1 delivery `op_id`. Consumed `actionId` receipts survive for the work's lifetime (not evicted by `seen_ops`'s 30-day TTL).
- **Out-of-order, stale & lifecycle:** Per-source revisions drop older events; gaps request `SupervisionSnapshot`. Mismatched `expectedFacts` return `stale` without burning budgets. **Hub → Actor move (Stage 7/8):** bumps `ownerGen`, invalidating prior intents; open cases re-sync snapshot while Rust receipts/budgets move with `session:<id>`. **Fork:** new identity, zero copied cases/budgets. **Clear:** closes old conversation cases, bumps `clearGen`. **Trash/Restore:** atomic idle-only Trash (`req-6d2x7b`) pauses Supervisor; Restore stays asleep until re-validated. **Delete:** tombstones `supervisor:<id>` with `session:<id>` in the deleted-actor journal (`req-hs7a09`).
- **Pack upgrades & rollback:** Pack persists `(pack_generation, policy_revision, state_schema_version)` with rule-namespaced `cases[ruleId]`. Older Packs preserve unknown keys and freeze unrecognized open cases cleanly (zero throws, avoiding `MAX_ATTEMPTS = 10` parking).
- **Capability similarity:** Rust computes eligible candidates from signed manifests + `models/models.json` + `models/catalog.json` / audited capability bands in `models/routing.json` + `.matrix/risk.toml` `avoid` facts + placement/account floors. Unmapped models fail closed under `same_tier`.

## Prioritized Case Table

Rules evaluate strictly from **P0 → P3**; at most one mutating action per causal
step; unknown `signalCode` defaults to `EscalateOnce` (tell person) with zero
mutation.

| Priority & Case | Signal & Reliability | Decider | Action & Rust Limit | Claude (`C1`–`C10`) |
| --- | --- | --- | --- | --- |
| **P0: Uncertain turn / delivery / notice** | `MayHaveSent`, `AbandonedUnknown`, `session_delivery_hold`, mid-turn drop, trailing `Busy -> Running` (High) | Core → Person | Fence + `RequestPause(human_required)`; 0 auto-retries or switches | Hard stop (`C2`) |
| **P0: Account blocked / suspended / revoked / policy / auth expired** | `AccountState::{Blocked, Suspended, NeedsAttention, VerificationRequired, LocationUnsupported}`, ACP `-32000`, repeated 401/403 (High) | Core → Person (switch non-Claude to other account) | Hold account (`stops_units`), 0 login loops; non-Claude may switch to healthy account | Whole-account person-only hold (`C4`, `matrix/claude-account-hold`); blocks all inbound; never Claude→Claude (`C6`); dormant 0-byte outbound allowed (`C7`) |
| **P0: Provider safety refusal / bad input** | Typed `StopReason::Refusal`, safety flag, `400 INVALID_ARGUMENT` (High) | Core → Person | Hold session, 0 retries, 0 cross-Provider moves | Hard stop (`C8`); ≥ 2 refused sessions in 1 h → whole-account `NeedsAttention` (`C4`) |
| **P0: Owner Stop / Pause / Pin / Budget / Deadline** | Owner command, Rust root-work budget or `deadline_at_ms` (High) | Core | Cancel pending interventions, `RequestPause` + `EscalateOnce` | Compliant (`C9`, `C10`) |
| **P0: Permission / elicitation / `docs.present` pending** | Pending request ID / approval ledger (High) | Human (Sup reminds) | Wait; existing 2 m reminder (`MAX_REMINDERS=3`); 0 auto-approvals | Compliant (`C2`, `C9`) |
| **P1: Quota exhausted (ordinary, known reset)** | Active `QuotaHolds`, Codex `usageLimitExceeded`/429, DeepSeek `isAvailable == false`, Claude `BackoffVerdict::Hopeless` + valid `resetsAt` (High) | Core eligibility + Sup policy | Slice 1: `Suggest` + `EscalateOnce` if reset > deadline. Slice 2/3: `RequestAdvance` (cap 3/30 m, 5/2 h) or `RequestPause(all_exhausted)` + 1 `Wake` | **OVH `claude-code` normal target (Slice 3):** inbound via fair FIFO, 1-at-a-time ≥ 60 s, ≤ 6/h, fresh `≤ 75%` 5h / `≤ 80%` 7d headroom (`C1`–`C5`, `C10`); never Claude→Claude (`C6`); when Claude exhausted, skip inbound & allow dormant 0-byte outbound (`C7`) |
| **P1: Quota nearly used up** | Fresh cached usage ≥ 95% (Medium) | Sup fixed rule | Record / `Suggest` only by default; opt-in `conserve_headroom` on non-Claude | Inbound gated at `≤ 75%` 5h / `≤ 80%` 7d (`C5`, 0 extra polls) |
| **P1: Rate limit (429) & overload (529/503)** | Structured 429 / `provider-overloaded` / 5xx (Med–High) | Core + Sup | Ordinary 429 → hold until reset; 3 overload failures/10 m → 5–30 m circuit + dormant switch. Only proven `not_dispatched` forwards prompt | Ordinary 429 skips Claude; **anomalous 429** (< 50% fresh usage or missing reset) → whole-account `UnknownRefusal` (`C4`). Inbound only if proven unsent (`C2`) |
| **P1: Model retired** | `model_retired` / `MODEL_NOT_FOUND` (High) | Core + Sup | `RequestAdvance` to listed same-band replacement, else `EscalateOnce` | Inbound to OVH Claude allowed (`C1`–`C5`); never Claude→Claude (`C6`) |
| **P1: No slot / crash / crash loop / Machine offline / disk-mem pressure / transient disconnect** | `capacity_waiters`, `crashed_drain`, `machine_control`, `HostResources`, L1/L1b (High) | Always-on Core (Sup notifies if deadline at risk) | Core owns drain, replay (≤ 180 s), slot wait & crash circuit; Sup only `EscalateOnce` on deadline breach (never restarts workers) | OVH offline → zero fallback route (`C1`); post-restart 60 s quiet window (`C3`); 0 auto-restarts (`C9`) |
| **P2: Background work / child finished unhandled or child gone** | S3 `peer_notices` / `WorkSummary` (`result_available && !result_consumed`), deleted/trashed child (High) | Sup fixed rule | Slice 4: `Suggest` / `EscalateOnce` (to `session:<parent>` or Owner); 0 duplicate notices | Compliant (`C9`: no Supervisor `RequestFollowUp`) |
| **P2: Context too large / compaction failed** | `provider-context-limit`, `compaction_update.failed` (High) | Core + Sup | Existing `context_rollover.rs` or `RequestRollover` (max 1/15 m, non-Claude) | `Suggest` only on Claude (`C9`) |
| **P3: Missing completion evidence** | Delegated/goal `STATUS: done` missing required test receipt / commit / `EVIDENCE` (High when contract declared) | Sup fixed rule | Slice 4 (first behaviour rule): `Suggest` / `EscalateOnce(parent)`; later max 1 `RequestFollowUp` on non-Claude/non-Antigravity | Local check + `EscalateOnce(parent)` only (`C9`) |
| **P3: Normal `EndTurn` ("stopped too early" vs waiting vs done) / repetition / compaction drift** | Unstructured normal `EndTurn` (118 Hawk samples, Low reliability today) | Offline study → optional DeepSeek adviser (Slice 5) | Stays **offline study** until precision ≥ 95% & 0 false continues on real decision waits; always `record_only` → `Suggest` first; advice only | Permanently off on Claude (`C9`) and Antigravity (`req-9d9b13`) |

**Out of scope for Supervisor:** Host OS/NixOS/disk repair, OAuth login/CAPTCHA,
approving permissions/spend/pushes/deploys, editing files or git conflicts,
mutating safety/OVH floors, rewriting prompts after refusals, cross-owner
actions, and mid-stream RPC replay (owned by **process supervisor** & runtime).

**Existing mechanism disposition:** Keep in Rust Core (**process supervisor**,
`crashed_drain`, `QuotaHolds`, `notification_intents`, S3 `peer_watches`/
`peer_notices`, `context_rollover`, `automations`, `workflows`, `ScheduleWakeup`,
`EXECUTOR_CONTRACT_V4`). Absorb progressively into Supervisor Pack rules:
reminder thresholds (after Stage 9), Codex-only `delegation_goal` (Slice 4+),
and `superagent` (retired in Slice 5). Multi-vendor `swarm:<id>` keeps board/
sharding and attaches optional `supervisor:<session_id>` per member.

## Implementation Slices & Shortest Safe Path to Automatic Switching

**Shortest safe path to automatic Provider switching (zero nice-to-haves):**
1. **Already shipped on `main` (`b6a9099b2`):** S1 (`session_agents`,
   `agent_switched`), S3 core (`session_work`, durable `peer_notices`/
   `approval_notices`, admission locks), `notification_intents` and
   `observability/signal-codes.toml`.
2. **Minimum required for Slice 2 (owner-interactive non-Claude auto-switch):**
   - **S2 minimal:** relax `src/core/session_agent_advance.rs:65`'s
     `!state.queue.is_empty()` for unclaimed pre-dispatch prompts, reset
     agent-scoped state, attach ≤ 10 KiB `session_context_digest.rs` digest.
   - **Hub Sunset Stage 1** (`"undeliverable"`, prefix→component routing, Log
     emptying), **Stage 2** (`session-rules`), **Stage 6** (transcript inbox)
     and **Stage 7** (non-Claude `session:<id>` actors). *(Does NOT wait for
     Stages 8, 9, 10 or 11!)*
   - **Rust `AccountSwitchGate` + Codex 429/`usageLimitExceeded` normalization**
     into `QuotaHolds` / `signal-codes.toml`.
3. **Minimum added for Slice 3 (OVH `claude-code` inbound + outbound):**
   - Prerequisite **`matrix/claude-account-hold`** (fixes `turn_end_listener`),
   - **Hub Sunset Stage 4** (`matrix/claude-safety` passing) + **Stage 8**
     (Claude `session:<id>` actors),
   - **Rust `C1`–`C10` enforcement** (fair FIFO, 60 s spacing, 6/h cap, 25%/20%
     cached headroom, default+named binding unification, ACP v2 retry audit) +
     cross-runtime-Machine OVH Split handoff for Hawk/Falcon Colocated sessions.

| Slice | Scope & Owned Paths | Entry Conditions | Success Measurement |
| --- | --- | --- | --- |
| **Slice 1 — One-way Hub Observe, `Suggest` & `EscalateOnce`** | `session-supervisor` Pack core (`contracts/actor-sdk-v1/session-supervisor-pack/**`), one-way rebuildable Hub observation adapter (`components/server-runtime/src/server/session_supervisor/**`), person-only Profiles `sp-…` (`components/store/src/session_folders/defaults.rs`, `store/preferences/**`), audited capability bands (`models/routing.json`), Codex/Claude typed quota signal recording (`observability/signal-codes.toml`, `src/acp.rs`, `plugins/codex/`), UI Suggest card (`web/src/supervisor/**`), and `EscalateOnce` via existing `notification_intents`. Zero Hub commands. | None (`b6a9099b2`); zero Hub writes | 0 Pack throws; 0 duplicate `notification_intents`; false alert rate < 1%; owner-acknowledged quota standstill & real Codex/Claude quota rate measured across 7+ traffic days |
| **Slice 2 — Auto-switch on owner-interactive non-Claude sessions (Codex, DeepSeek, opted-in Matrix-Pi)** | Rust `AccountSwitchGate` (fair waiting, reservations, hard budgets/attempts), `session:<id>` closed 6-action gate (`components/server-runtime/src/actor_runtime/**`, `session_supervisor/**`), S2 queued-prompt advance (`session_agents/advance.rs`, `session_context_digest.rs`), `sessions.supervisor_enabled` kill switch (`src/config/schema.rs`), additive `agent_switched` marker & UI controls. | Slice 1 + **S2 minimal** + **Hub Sunset Stages 1, 2, 6, 7** (no Stages 8–11; no Hub adapter) | Median quota standstill on Codex/DeepSeek/Pi drops to **< 15 s**; **0** lost/duplicated prompts across CP crash tests; 2-min Switch-Back Undo **< 5%**; **0** Claude/Antigravity/delegated-child auto-switches |
| **Slice 3 — Auto-switch into & out of OVH `claude-code` (`C1`–`C10`)** | Enables `sessions.supervisor_claude_switch_enabled = true`; Rust `AccountSwitchGate` Claude FIFO queue, 60 s spacing, 6/h cap, 25%/20% cached headroom, default+named account unification, ACP v2 retry audit, fake-only `claude_c1`..`claude_c10` suite, and Hawk/Falcon Colocated ↔ OVH Split handoff (`components/wire/`, `components/machine/`, `src/remote_runtime/session_agent_advance.rs`). | Slice 2 + **`matrix/claude-account-hold`** + **Hub Sunset Stages 4 & 8** + **P2/P3 (`chg-qrmhf1`)** | All 10 fake-only `claude_c1`..`claude_c10` & Stage 4 fake-OVH checks 100% green (**0** extra usage polls, byte-identical `PassthroughBaseline`, **0** waves, **0** Claude→Claude rotations, **0** bytes on outbound); **0** account warnings |
| **Slice 4 — Missing completion evidence & unhandled finished work (Pack-only rules)** | Adds `missing_evidence.ts` (first behaviour rule) and `unhandled_work.ts` (`WorkSummary` projection) via Blue/Green Pack swap with zero Controller restart; graduates `record_only` → `Suggest` → `EscalateOnce` (and later bounded non-Claude `RequestFollowUp`). | Slice 1 (Suggest/Escalate) or Slice 2 (FollowUp) | ≥ 90% actionable precision on Suggest; zero false nudges on waiting/done turns; zero Core changes required |
| **Slice 5 — Optional DeepSeek adviser offline study, delegated-child contract & `superagent` retirement** | Offline 118+118 blind benchmark comparing deterministic baseline vs `deepseek-flash` (facts-only vs redacted tail) vs 1 non-Claude alt (`models/pilots/**`, `evals.sqlite`). Only if precision ≥ 95% and **0** false continues on decision waits: ship opt-in Class 3 `supervisor.model_eval` (`src/supply/custody.rs` Service vault + `supply_descriptor/deepseek.json` + `openai_compat` JSON builder, 10 s / 1 attempt, $0.02/day cap, off by default) and retire `server/superagent/`. Separately amend delegation binding contract if delegated-child switching is later wanted. | Slice 4 + offline benchmark pass + owner opt-in | Offline: ≥ 95% precision, **0** false decision-wait continues, ≥ +10 pp over deterministic baseline, ≥ 98% valid JSON; live cost ≤ $0.02/day; zero unconsented text sent to PRC |

## Delta

### ADDED req-ap5w01: Optional Supervisor Pack actor is strictly separated from Rust session facts and authority

Each opted-in session runs one lazy TypeScript Pack actor
(`supervisor:<session_id>`, component `session-supervisor`, no aliases) sharing
one stateless `workerd` pool, adding zero fields to `HubInner` and zero legacy
main-Store tables. Rust owns all session facts, hard budgets, attempt counters,
consumed causal `actionId` receipts, owner grants and `NeverGrantableCeiling`.
A missing, stopped or parked Pack leaves `session:<id>` behaving unchanged.

- Verified-by: manual:planned for Slice 1/2 — Pack statelessness check, hostile-Pack tests proving Rust enforces hard budgets and `NeverGrantableCeiling`, and degraded-Pack tests

### ADDED req-ap5w02: Hub-owned sessions are observed one way only; automatic actions flow over K1 after Stage 7/8

Before a session moves to `session:<id>` on the ledger (Stage 7 non-Claude;
Stage 8 Claude), `supervisor:<session_id>` only observes Hub/Store state one
way via rebuildable `SupervisionSnapshot`s and emits `Suggest` or one
deduplicated `EscalateOnce` through existing `notification_intents`. Zero
commands enter the Hub and no two-database commit protocol is added. After
Stage 7/8, commands flow natively over K1 with multi-fact `expectedFacts`
revalidation and work-lifetime `actionId` deduplication.

- Verified-by: manual:planned for Slice 1/2 — lag/restart snapshot rebuild tests, `notification_intents` dedupe tests, and Hub→Actor move generation-fencing tests

### ADDED req-ap5w03: Single Rust AccountSwitchGate owns fair waiting, spacing and reservations across all sessions

Fair queuing, spacing, headroom checks, concurrency limits and atomic switch
reservations belong to the Rust Account/Quota domain (`AccountSwitchGate` in
`provider_accounts/controls` + `native_admission.rs`), never a second
TypeScript capacity scheduler. Shared-cause account outages coalesce to one
owner notification per `(owner, cause_id, epoch)` and serialize waiting
sessions without waves or retry amplification across the delegation tree (depth
≤ 2 edges, Rust root-work budget).

- Verified-by: manual:planned for Slice 2/3 — 16-session concurrent exhaustion tests, depth-2 anti-amplification tests and shared-cause alert coalescing tests

### ADDED req-ap5w04: OVH claude-code is admitted as an automatic switch target strictly under Rust invariants C1–C10

Consuming prerequisite `matrix/claude-account-hold` and gated behind Hub Sunset
Stage 4 (`matrix/claude-safety`) and `sessions.supervisor_claude_switch_enabled`,
Rust enforces `C1`–`C10` independently of any Pack or model: OVH `claude-code`
path only with byte-identical `PassthroughBaseline` and zero fallback route
(`C1`); exact-once delivery of proven-unsent waiting prompts only (`C2`);
shared per-account `AccountSwitchGate` unifying default and named bindings,
unchanged concurrency, fair FIFO queue, 1-at-a-time ≥ 60 s spacing, ≤ 6/h,
≥ 60 s post-reset/restart/release quiet window (`C3`); whole-account
person-only holds on high-risk signals vs ordinary `RateLimited` skip (`C4`);
cached collector headroom (`≤ 75%` 5h, `≤ 80%` 7d, `!stale`, ≤ 10 m, 0 extra
polls, `C5`); zero Claude→Claude rotation (`C6`); dormant 0-byte outbound
switch-away via local Rust digest (`C7`); safety refusals never retried or
moved (`C8`); Supervisor-written prompts/retries/adviser OFF on Claude (`C9`);
and fail-closed kill switch/Pack boundary (`C10`).

- Verified-by: manual:planned for Slice 3 — fake-only Rust test suite `claude_c1`..`claude_c10` (zero live Anthropic traffic) and Stage 4 fake-OVH `PassthroughBaseline` check

### ADDED req-ap5w05: Automatic provider switching starts with dormant owner-interactive sessions and preserves work at most once

`RequestAdvance` executes only on dormant owner-interactive sessions (delegated
and orchestrated children stay non-switchable under `chg-dn35k8` / `chg-y04py9`
until separately amended), retains unclaimed queued prompts, S3 work, durable
approvals and drafts, attaches a ≤ 10 KiB local Turn-0 digest, enforces Rust
anti-flapping caps (3/30 m, 5/2 h) and capability-band floors (`models/routing.json`),
writes an S1-compatible `agent_switched` marker and always allows manual Switch
Back and Pin. Antigravity stays bound by `req-zvd62w` and `req-9d9b13`.

- Verified-by: manual:planned for Slice 2 — S2 queued-prompt crash-injection tests, anti-flap fuzzing, S1-reader compatibility tests and Antigravity contract refusal tests

### ADDED req-ap5w06: Signals reuse signal-codes.toml, rules prioritize P0–P3, and unknown codes default to telling the person

All Supervisor inputs wrap registered `observability/signal-codes.toml` codes
(`req-fs2rgm`), evaluate strictly in P0→P3 priority order, preserve unknown
Pack keys cleanly across Blue/Green upgrades and LKG rollbacks, default
unrecognized codes to `EscalateOnce` with zero mutation, and start behaviour
rules with objective missing completion evidence while keeping "stopped too
early" in offline study.

- Verified-by: manual:planned for Slice 1/4 — signal-registry projection tests, unknown-code escalation tests, Pack N+1→N rollback tests and `missing_evidence` fixture tests

### ADDED req-ap5w07: Optional DeepSeek plain-API adviser is off by default, advice-only, strictly budgeted and gated by offline evaluation

Optional `supervisor.model_eval` runs as a Class 3 `Unverifiable` K2 effect
(`sends_prompt() == true`, 30 s spaced, 10 s timeout, 1 attempt, 0 retries,
non-Claude only), reading an explicitly owner-bound Service `deepseek-api-key-v1`
vault (`src/supply/custody.rs`, never Machine credential files), sending
structured facts only by default (no transcripts, files, diffs or secrets),
validating closed `JudgeOutputV1` JSON, enforcing per-session ($0.002/day, 2
calls) and host ($0.02/day, 20 calls) Rust caps, degrading cleanly to fixed
rules/person on any failure, and remaining off until passing the 118+118
offline benchmark (≥ 95% precision, 0 false continues on decision waits).

- Verified-by: manual:planned for Slice 5 — fake-HTTP 401/402/429/503/timeout/empty-JSON tests, budget cap tests, no-Machine-credential-read test and offline benchmark report

## Verification

1. **Pack & rollback suite (`bun test contracts/actor-sdk-v1/session-supervisor-pack/`):**
   P0–P3 precedence, statelessness, unknown-code `EscalateOnce`, `missing_evidence`
   & `unhandled_work`, stale/out-of-order `expectedFacts`, Pack N+1 → N rollback.
2. **Rust Core, crash & hostile-Pack suite:** hard budget/attempt/action-ID
   enforcement, `NeverGrantableCeiling`, one-way Hub snapshot rebuild,
   `notification_intents` deduplication, S2 queued-prompt crash recovery,
   Hub→Actor move fencing and Fork/Clear/Trash/Delete lifecycle tests.
3. **Fake-only Claude `C1`–`C10` & Stage 4 OVH suite:** all 10 fake-only tests
   (`claude_c1`..`claude_c10`), fake-OVH `PassthroughBaseline`, default+named
   account binding unification, ACP v2 retry audit, zero live Anthropic traffic.
4. **Fake-HTTP adviser & offline benchmark (Slice 5):** 401/402/429/503/timeout/
   whitespace-JSON degradation, structured-facts-only serialization, daily cap
   enforcement, and 118+118 blind benchmark.

- Verified-by: check:docs-index-check
- Verified-by: manual:stage 1 specification verified with `vasco spec check --base=origin/main --strict`, `vasco spec check-diff origin/main..HEAD` and `just docs-index-check`

## Open Product Questions for the Owner

*(Already settled: product name **Supervisor** / `session-supervisor` /
`supervisor:<session_id>`, off by default, delegation stays on `session_id`,
and OVH `claude-code` is allowed as an automatic target with strict protection.)*

1. **Claude headroom & pacing defaults (`C3`, `C5`):** Accept the `[ASSUMPTION]`
   defaults of **25% 5-hour / 20% weekly** headroom reserve and **1-at-a-time,
   ≥ 60 s spacing, max 6/hour (60 s post-reset/restart quiet window)**?
   *Recommendation:* Accept these owner-tunable defaults, which keeps a quarter
   of Claude's short window free for manual sessions and prevents bursts while
   still failing over a 4–6 session workload within minutes.
2. **Antigravity switching (`req-zvd62w`):** Keep Antigravity Suggest-only
   permanently, or amend `req-zvd62w` later to allow switching *away* from
   exhausted Antigravity to Codex/DeepSeek (still forbidding Antigravity
   account rotation)?
   *Recommendation:* Keep Antigravity Suggest-only in Slices 1–2 and amend
   `req-zvd62w` later for outbound switch-away only, which preserves today's
   custody contract while eventually relieving exhausted accounts without
   sending them extra traffic.
3. **Default capability floor & switch-back policy:** Default automatic
   switching to **`same_tier`** capability matching and **`manual`** return?
   *Recommendation:* Default to `same_tier` and `manual` return, which prevents
   silent quality downgrades and avoids paying a second cold-cache prompt-write
   cost mid-task.
4. **Paid API work targets & `matrix-pi-anthropic`:** Keep paid API-key work
   Agents (`deepseek-harness`, `matrix-pi-deepseek`, `matrix-pi-openai`) strict
   owner-listed opt-in with a warning chip, and keep `matrix-pi-anthropic`
   outside automatic Claude switching initially?
   *Recommendation:* Require explicit listing with a warning chip and start
   Slice 3 with OVH `claude-code` only, which avoids surprise API bills and
   keeps unbenchmarked models from silently replacing flagship sessions.
5. **DeepSeek adviser offline study & facts-only scope:** Approve the 118+118
   blind offline study on `deepseek-flash` (structured facts only by default,
   $0.02/day cap, off by default, funded via explicit Service vault binding)?
   *Recommendation:* Approve the facts-only offline study before any live use,
   which verifies whether an adviser beats fixed rules at ~$0.01/day without
   sending transcripts, code or secrets to PRC-hosted servers.
