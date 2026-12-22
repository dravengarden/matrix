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
- **Shortest safe path & prerequisites:** Automatic switching starts with
  **owner-interactive sessions** on an explicit non-Anthropic, non-Antigravity
  vendor allowlist (`codex`, `deepseek`, `matrix-pi-openai`, `matrix-pi-gemini`;
  Slice 2: ledger-native S2 + Stage 7), then **same-runtime-Machine OVH
  `claude-code`** (Slice 3a: `matrix/claude-account-hold` prerequisite + Stage 4
  Claude check + Stage 8). Cross-Machine moves between Hawk/Falcon and OVH are
  a **separate later slice (Slice 3b)** with their own dual-journal protocol.
  Delegated-child switching requires a separate contract update (`chg-dn35k8`,
  `chg-y04py9` Invariant 3), while Slice 1 already covers delegated quota waits
  via parent `peer_watch` observation.
- **Optional plain-API adviser:** DeepSeek (`deepseek-flash`) is an optional,
  off-by-default Class 3 adviser with a closed schema and structured-facts-only
  default input, never needed for switching, holds or notifications.

Background evidence, live Hawk counts, external citations and cost math live in
[appendix.md](appendix.md).

## Core Invariants

1. **Rust authority ceiling (`NeverGrantableCeiling`) & automatic operation
   identity:** Hard budgets, used attempts, cooldowns, grants, floors, root-work
   visited accounts / refused work IDs and consumed `action_id` receipts live in
   Rust (`session:<id>` / root work / `AccountSwitchGate`), never in Pack state.
   An automatic switch is its own owner-granted automatic operation (never
   inheriting the creating person's `Input::Trigger == "person"` identity),
   targets an explicit `(agent_id, revision)`, must pass both `switch_agents`
   grant and the target account's `agent_initiated_use`, and requires a narrow
   amendment to `chg-dn35k8` decisions 16 & 19 for owner-interactive sessions.
   No Pack, MCP caller or model output may approve permissions/elicitations/
   `docs.present`, sign in or refresh OAuth, spend unlisted money, pick unlisted
   or gated tiers (`Fable`, `Astra > high`), push/merge/deploy/publish, widen
   tools/MCP/sandbox/`owns`/floors, replay uncertain effects, bypass `Blocked`/
   `PolicyViolation`/`Pinned`/`Off` or delete resources.
2. **At-most-once, queue-item binding & irreversible advance boundary:**
   `RequestAdvance` is bound to **one immutable owner-written queue item**
   (`queueItemId`, content digest, `cmid`, `queueRev`, `content_origin`,
   `trigger`), requires `compute_dispatch_origin(...) == Owner` plus independent
   `not_dispatched` evidence (never `TurnEnd` error text), is rechecked at
   reservation, commit and handoff, and covers **only that prompt** (never
   draining subsequent notices). `planned` advances may cancel on revoke/Pin/Off;
   once `machine_advanced`, identity/journal reconciliation MUST commit forward
   (separating settlement right from dispatch right — revoked targets stay
   stopped with the queue intact). No prompt or notice is lost or repeated.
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
| **C2** | `session:<id>`, `native_admission.rs`, `scheduler.rs` | **Exact-once bound owner queue item only; zero probes or uncertain resends:** Bind the switch to **one immutable owner queue item** (`queueItemId`, content digest, `cmid`, `queueRev`, `compute_dispatch_origin == Owner`), rechecked at reservation, commit and handoff, with independent `not_dispatched` evidence (never `TurnEnd` error). Send ONLY that prompt + locally built Turn-0 digest, once (never draining subsequent notices). Zero probes, warm-ups or resends of `MayHaveSent`/`AbandonedUnknown`/`session_delivery_hold`/trailing `Busy -> Running`. | `claude_c2_exact_once_waiting_prompt_no_probes_or_uncertain_resend`: pre-dispatch Codex failure switches into fake Claude and delivers bound owner prompt once; editing/removing item so a peer notice moves to head, post-`reserve_for_write` disconnect, trailing `Busy -> Running` and probe all refused with 0 frames. |
| **C3** | `AccountSwitchGate` (`provider_accounts/controls` + `native_admission.rs`) | **One shared per-account Rust gate, unchanged concurrency, 1-at-a-time spaced inbound & fair FIFO queue (zero waves):** Covers both default and named bindings of the same Claude account (`controls.rs:governed`). Existing concurrency/resource limits never increase (never defaulting to unbounded `Concurrent`). Multi-session failovers, resets, restarts and hold releases wait in **one fair FIFO queue**, admit **1 at a time**, spaced **≥ 60 s**, capped at **≤ 6/rolling 60 m** and **≤ 20/24 h**, after a **≥ 60 s quiet window** on restart/reset/hold-release (`[ASSUMPTION]`). | `claude_c3_shared_gate_fifo_pacing_and_no_waves`: 12 fake Codex sessions fail simultaneously + simulate reset, Controller restart and hold release → strict FIFO order, concurrency ≤ baseline cap, 0 switches in 60 s quiet window, ≥ 60 s spacing, 7th switch in 1 h waits cleanly. |
| **C4** | `provider_account_controls`, `matrix/claude-account-hold`, `AccountSwitchGate` | **Clear account rejection holds the account; weak signals only pause new auto-switches into it:** Clear login/auth rejection, verification/location, suspension or policy notice locks the **entire account** in `provider_account_controls` (`stops_units` where applicable, person-only release). Weak signals (429 without clear cause/reset, usage mismatch, or 2 independent safety refusals) **only pause new automatic switches into that account** and inform the owner — they **never** call `stops_units` and **never** block owner-sent prompts (person clears auto-pause). Ordinary matched `RateLimited(resetsAt)` simply skips Claude. | `claude_c4_clear_hold_vs_weak_auto_pause_and_ordinary_quota`: clear auth/verification/suspension holds whole account + blocks units until person release; unexplained 429 or 2 independent refusals pause only new auto-inbound switches while running units and manual owner prompts continue; ordinary `RateLimited(resetsAt)` skips cleanly. |
| **C5** | `AccountSwitchGate`, cached `claude-code` usage collector | **Admission threshold & at most 1 auto-switch per fresh usage observation (zero extra polls):** Automatic inbound switch requires a cached collector snapshot present, `!stale`, unexpired across reset boundaries, **≤ 10 min old** (matching `observed_at_ms` & account generation), with applicable windows meeting **`five_hour ≤ 75%`** and **`seven_day` / scoped `≤ 80%`** admission thresholds (`[ASSUMPTION]`; distinguish verified `not_applicable` e.g. Ultra without `five_hour` from `unknown`, which fails closed). **At most ONE automatic inbound switch per fresh successful usage observation** — the next waits for the regular 5-min collector update (**0** extra polls). | `claude_c5_admission_threshold_one_per_observation_zero_extra_polls`: test 76% 5h, 81% 7d, 11 m / post-reset snapshot, `stale: true`, unknown window → skipped with **0** extra collector calls; fresh 74%/79% admits 1st switch, holds 2nd until next observation; verified `not_applicable` 5h with fresh 7d ≤ 80% admitted. |
| **C6** | `session:<id>`, `AccountSwitchGate` | **Zero Claude-to-Claude rotation across multi-hop switches:** Rust root-work record persists the original Claude account and all accounts visited by automatic switches across restarts/cases, permanently refusing direct (`Claude A → Claude B`) and multi-hop (`Claude A → Codex → Claude B`) rotation onto another Claude account. | `claude_c6_forbids_direct_and_multihop_claude_rotation`: `Claude A → Claude B` and `Claude A → Codex → Claude B` (same root work, across restart) both return `refused(claude_rotation_forbidden)`, 0 frames to `Claude B`. |
| **C7** | `session:<id>`, `session_context_digest.rs`, `AccountSwitchGate` | **Dormant outbound switch-away sends 0 bytes to Claude:** Moving waiting work away from an ordinarily exhausted Claude session requires confirmed dormancy (running turn or trailing `Busy -> Running` untouched), non-Anthropic target (`vendor != "anthropic"`, respecting `req-zvd62w`), zero refusal hold (`C8`), and a local Rust digest with zero closing/summary/compaction RPC to Claude. | `claude_c7_outbound_switch_away_zero_claude_traffic`: 1 running + 1 dormant fake Claude session on exhausted account → running untouched until `EndTurn`; dormant moves to fake Codex via local digest with **0 bytes / 0 RPCs** on fake Anthropic transport. |
| **C8** | `session:<id>`, `session_context_digest.rs`, `AccountSwitchGate` | **Safety refusals never retry, never move and never leak into handover digests:** On `StopReason::Refusal` or provider safety flag, record refused work IDs permanently on the Rust root-work record, keep session hold across trailing `Busy -> Running`/idle/reconnect, forbid retrying or moving that work across Providers, **exclude refused requests and partial outputs from `session_context_digest.rs`**, and on 2 independent refusals pause only new auto-inbound switches (`C4`, never stopping running units). | `claude_c8_safety_refusal_never_retries_moves_or_leaks_digest`: inject `StopReason::Refusal` + trailing `Busy -> Running` + new explicit turn + switch to fake Codex → refused work cannot auto-move, `session_context_digest.rs` omits refused request/partial reply, 2nd refusal pauses auto-inbound only. |
| **C9** | `session:<id>`, `scheduler.rs`, `AccountSwitchGate` | **Supervisor-written prompts, retries and adviser calls stay OFF on Claude:** Reject every Supervisor-originated `RequestFollowUp`, `RequestRollover`, worker restart and `supervisor.model_eval` targeting a Claude session; audit active ACP v2 paths so Supervisor never stacks on hidden retries. | `claude_c9_forbids_supervisor_generated_prompts_and_retries`: hostile Pack emits `RequestFollowUp`, `RequestRollover`, restart and `supervisor.model_eval` on fake Claude → all refused, 0 frames. |
| **C10** | `session:<id>`, `src/config.rs`, `AccountSwitchGate` | **Migration gate, irreversible advance settlement, kill switch & fail-closed Pack boundary:** Automatic Claude switching stays off behind `sessions.supervisor_claude_switch_enabled = false` until Stage 4 (`matrix/claude-safety`) passes. Revoking grant/kill-switch/Pin during `planned` cancels cleanly; once `machine_advanced`, Rust settles identity/journal forward while keeping target stopped/undispached with queue intact. Crashed Pack or malformed JSON fails closed to manual Claude. | `claude_c10_migration_gate_advance_settlement_and_fail_closed`: flag off blocks auto switches; revoke/Off/Pin at `planned` cancels; revoke/Off/Pin after `machine_advanced` settles journal with target stopped & queue intact; crashed fake `workerd` + garbage JSON → 0 mutations, 0 frames. |

## Actor Message, Command & Consistency Contract

No new Actor ABI primitives; reuses `Actor`, `Log`, `Message`, `Wake`, `Effect`
and `Object` (`chg-zvd8v2`), and `observability/signal-codes.toml` (`req-fs2rgm`)
for registered signal codes.

| Payload / Effect | Direction | Key Fields & Semantics |
| --- | --- | --- |
| `supervisor.attach` / `supervisor.config` | Owner ingress → `supervisor:<id>` | Explicit `component_turn("session-supervisor", ...)` init (`enabled`, `ownerGen`, `snapshot`; Slice 2+ adds `profileId`, `profileRev`, `policyRef`). Off sessions create zero rows |
| `SupervisionSnapshot` | Hub observer (pre-Stage 7) or `session:<id>` → `supervisor:<id>` | Authoritative finite projection: `sessionRef { homeId, homeEpoch, sessionId, incarnation, ownerGen, clearGen, agentNo }`, `revisions { sessionRev, queueRev, accountControlRev, grantRev }`, `queueHead? { queueItemId, cmid, contentDigest, origin, trigger }`, `workSummary`, `watchedChildren`, `blockers`, `usableAgents` |
| `FactsChanged` | `session:<id>` / Hub observer → `supervisor:<id>` | `source`, `sourceRev`, `causeId`, `signalCode`, `certainty`, `deliveryState`, `evidenceRefs` (wraps registered `observability/signal-codes.toml` code; never parses shown prose, prompts, files or secrets) |
| `matrix.wake` | Ledger `Wake` → `supervisor:<id>` | `caseId`, `caseGen`, `dueAt` (internal policy timer only; never implicit `ScheduleWakeup`) |
| `InterventionRequested` | `supervisor:<id>` → `session:<id>` (post-Stage 7/8) or Rust notification producer (Slice 1) | `actionId`, `caseId`, `expectedFacts` (`incarnation`, `ownerGen`, `clearGen`, `agentNo`, `sessionRev`, `queueRev`, `queueItemId?`, `contentDigest?`, `cmid?`, `accountControlRev`, `grantRev`, `workStepId`), `grantRef`, `action` |
| `InterventionDisposition` | `session:<id>` → `supervisor:<id>` | `actionId`, `status` (`accepted` \| `refused` \| `stale`), `reasonCode`, `receiptRef`, `currentFacts` |
| `InterventionOutcome` | `session:<id>` → `supervisor:<id>` | `actionId`, `outcome` (`applied` \| `not_applied` \| `partial` \| `unknown`), `evidenceRef` |
| `WorkReported` | Child work owner → `session:<parent>` | `rootWorkId`, `workId`, `attempt`, `outcome`, `evidenceRef`, `noticeId` (always lands on `session:<parent>`, which projects to `supervisor:<parent>` if attached) |
| `supervisor.model_eval` | `supervisor:<id>` → Rust K2 `scheduler.rs` (`matrix.effect`) | Optional Class 3 `Unverifiable` (`sends_prompt() == true`, 30 s spaced, 0 K2 retries after `MayHaveSent`, 10 s HTTP timeout, 1 attempt). Input: structured facts only by default (≤ 4 KiB; redacted tail opt-in only after A/B). Output: closed `JudgeOutputV1` (`done` \| `waiting` \| `possibly_unfinished` \| `unknown`, `evidence_ids`, `reason_code`, `confidence`). Advice only; Core checks every action. |

**Closed action set emitted by `supervisor:<session_id>` (6 actions; `Noop`/`Wait` are internal):**

| Action | Allowed Phase | Rust Preconditions & Effect |
| --- | --- | --- |
| `Suggest` | Slice 1+ | Read-only UI card/chip (reason, reset time, eligible candidates, cold-cache cost note). Zero provider traffic. |
| `EscalateOnce` | Slice 1+ | Dedicated prompt-free Rust notification producer writes one deduplicated owner intent in `notification_intents` keyed by Rust-generated **`(owner, causeId, causeEpoch)`** (`supervisor-quota:<owner>:<causeId>:<causeEpoch>`); `input_still_waits()` directly re-checks owner, opt-in, active hold and waiting work before send; coalesces 12 sessions on 1 account to 1 alert; replay/restart/rebuild never re-notifies. |
| `RequestAdvance` | Slice 2+ (non-Anthropic, non-Antigravity allowlist), Slice 3a+ (same-Machine OVH Claude) | Bound to one owner queue item (`queueItemId`, digest, `cmid`, `queueRev`, `compute_dispatch_origin == Owner`, proven `not_dispatched`), explicit `(agent_id, revision)` passing `switch_agents` AND target `agent_initiated_use`, dormant, zero uncertain effects, approved by Rust resolver + `AccountSwitchGate` (Claude: 1 per fresh observation, fair FIFO, thresholds `C5`), retains unclaimed queue & S3 work + ≤ 10 KiB local Turn-0 digest excluding refused content (`C8`), dispatches ONLY that bound prompt. |
| `RequestFollowUp` | Slice 4+ (non-Claude, non-Antigravity) | Idle `EndTurn`, verified unmet acceptance evidence or goal contract, within Rust root budget, Class 3 prompt spacing (`C9` & `req-9d9b13` forbid on Claude/Antigravity). |
| `RequestRollover` | Slice 4+ (non-Claude) | Dormant, `provider-context-limit` or cold cache, `rollover_on_context` grant (`C9` forbids on Claude). |
| `RequestPause` | Slice 2+ | Always narrowing: pauses auto-drain, parks with `all_exhausted` or `human_required` banner and 1 durable `Wake` if reset is known. |

**Consistency, lifecycle & Pack upgrades:**
- **Causal action identity:** `actionId = hash(homeId, incarnation, rootWorkId, causeId, stepId, slot)` with canonical payload digest — **never includes runtime `homeEpoch`** (which increments on every live restart in `ledger.rs:283`; `homeEpoch` fences stale executors/messages only). Separate from K1 delivery `op_id`; consumed `actionId` receipts survive for the work's lifetime (not evicted by `seen_ops`'s 30-day TTL or 7-day notification pruning).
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
| **P0: Provider safety refusal / bad input** | Typed `StopReason::Refusal`, safety flag, `400 INVALID_ARGUMENT` (High) | Core → Person | Hold session, record refused work ID on root work, exclude from digest, 0 retries, 0 cross-Provider moves | Hard stop (`C8`); 2 independent refusals pause only new auto-inbound switches (`C4`, never `stops_units` or blocking owner prompts) |
| **P0: Owner Stop / Pause / Pin / Budget / Deadline** | Owner command, Rust root-work budget or `deadline_at_ms` (High) | Core | Cancel `planned` interventions; if already `machine_advanced`, settle identity/journal forward with target stopped & queue intact (`C10`) | Compliant (`C9`, `C10`) |
| **P0: Permission / elicitation / `docs.present` pending** | Pending request ID / approval ledger (High) | Human (Sup reminds) | Wait; existing 2 m reminder (`MAX_REMINDERS=3`); 0 auto-approvals | Compliant (`C2`, `C9`) |
| **P1: Quota exhausted (ordinary, known reset)** | Existing confirmed `QuotaHolds` & cached usage (Slice 1; missing facts stay `unknown`, zero prose parsing); Slice 2+ adds normalized non-Claude signals (High) | Core eligibility + Sup policy | Slice 1: `Suggest` (reason, reset, usable agents) + `EscalateOnce` (`(owner, causeId, causeEpoch)`). Slice 2/3a: `RequestAdvance` on bound owner prompt (cap 3/30 m, 5/2 h) or `RequestPause(all_exhausted)` + 1 `Wake` | **OVH `claude-code` normal target (Slice 3a, same-Machine):** inbound via fair FIFO, 1 per fresh observation, 1-at-a-time ≥ 60 s, ≤ 6/h, `≤ 75%` 5h / `≤ 80%` 7d threshold (`C1`–`C5`, `C10`); never direct or multi-hop Claude→Claude (`C6`); when Claude exhausted, skip inbound & allow dormant 0-byte outbound (`C7`) |
| **P1: Delegated executor waiting on confirmed quota hold (≥ 10 m)** | Opted-in parent's authenticated `peer_watch` (`sender + target + creation prompt + task_id`) blocked on confirmed quota hold ≥ 10 m (High) | Sup fixed rule (parent observes) | Slice 1 (Case 2): show reason in parent work view + `EscalateOnce` to owner; **never** wakes planner, switches child or resends prompt | Compliant (`C1`–`C10`; read-only observation + owner alert) |
| **P1: Quota nearly used up** | Fresh cached usage ≥ 95% (Medium) | Sup fixed rule | Record / `Suggest` only by default; opt-in `conserve_headroom` on non-Claude | Inbound gated at `≤ 75%` 5h / `≤ 80%` 7d, max 1/observation (`C5`, 0 extra polls) |
| **P1: Rate limit (429) & overload (529/503)** | Structured 429 / `provider-overloaded` / 5xx (Med–High) | Core + Sup | Ordinary 429 → hold until reset; 3 overload failures/10 m → 5–30 m circuit + dormant switch. Only proven `not_dispatched` forwards bound owner prompt | Ordinary 429 skips Claude; **unexplained 429** (missing reset / usage mismatch) pauses only new auto-inbound switches + tells owner (`C4`, never `stops_units` or blocking owner prompts). Inbound only on bound `not_dispatched` owner prompt (`C2`) |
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
2. **Minimum required for Slice 2 (owner-interactive allowlisted non-Anthropic,
   non-Antigravity sessions: `codex`, `deepseek`, `matrix-pi-openai`,
   `matrix-pi-gemini`):**
   - **Hub Sunset Stages 1–7 + backup verification** (including transitive
     Stages 3, 4, 5 required by Stage 6; does NOT wait for full Stages 9–11):
     ledger-native advance journal, reservation, marker & projection commit in
     Stage 7, plus work-lease/notice interop with still-legacy S3 producers and
     S1 Machine protocol compatibility.
   - **S2 queued-prompt advance** bound to one immutable owner queue item
     (`C2`), narrow amendment to `chg-dn35k8` decisions 16 & 19, target
     `agent_initiated_use` check, explicit `(agent_id, revision)` destination
     and `session_context_digest.rs` excluding refused turns.
   - **Rust `AccountSwitchGate`** + normalized non-Claude quota signals (separate
     worker/protocol release where needed — never parsing prose).
3. **Minimum added for Slice 3a (same-runtime-Machine OVH `claude-code`):**
   - Prerequisite **`matrix/claude-account-hold`** + **Hub Sunset Stages 4 & 8**
     + **Rust `C1`–`C10`** (default+named binding unification, ACP v2 retry
     audit, 1 switch per fresh usage observation, weak-signal auto-pause).
   - **Slice 3b (separate later slice):** Hawk/Falcon ↔ OVH cross-Machine
     advance protocol (dual-end journals, source retirement proof, destination
     admission, independent OVH release if Machine changes are required).

| Slice | Scope & Owned Paths | Entry Conditions | Success Measurement |
| --- | --- | --- | --- |
| **Slice 1 — Narrowed one-way Observe, `Suggest` & `EscalateOnce` (Cases 1 & 2)** | `session-supervisor` Pack (`contracts/actor-sdk-v1/session-supervisor-pack/**`, started via explicit `component_turn("session-supervisor", ...)`), per-session opt-in (off by default) + global `sessions.supervisor_enabled` kill switch (no folder inheritance, profile editor or capability bands), one-way rebuildable Controller observer using **only existing Controller state & cached usage** (missing facts stay `unknown`, zero prose parsing, zero Hub writes, zero worker/OVH/plugin edits), Case 1 (session queued work waits on confirmed quota hold) + Case 2 (delegated executor prompt waits ≥ 10 m on confirmed quota hold observed via opted-in parent's `peer_watch`), dedicated prompt-free Rust notification producer (`(owner, causeId, causeEpoch)`, live `input_still_waits()` re-check, 0 replay pushes), and compact Desktop/Phone UI opt-in + notice + Storybook stories (`components/server-runtime/src/server/session_supervisor/**`, `components/server-runtime/src/server/notifications.rs`, `web/src/supervisor/**`). | None (`b6a9099b2`); zero Hub writes; zero worker/OVH edits | 0 Pack throws; off = 0 actors; 12 sessions on 1 account → 1 notification; 0 replay/restart/ended-hold pushes; measures signal coverage, confirmed quota rate & unknown share |
| **Slice 2 — Auto-switch on owner-interactive allowlisted non-Anthropic/non-Antigravity sessions** | Explicit backend/vendor allowlist (excluding ALL Anthropic incl. `matrix-pi-anthropic` and Antigravity), folder defaults + Profiles + audited capability bands, Rust `AccountSwitchGate` & root-work visited-account/refused-work ledger, ledger-native S2 advance bound to 1 owner queue item + explicit `(agent_id, revision)` + `agent_initiated_use` check, `chg-dn35k8` #16/#19 amendment, digest refusal exclusion, irreversible `machine_advanced` settlement. | Slice 1 + **Hub Sunset Stages 1–7 + backup verification** + ledger-native S2 + S3 interop + S1 Machine compat | Median quota standstill on allowlisted vendors **< 15 s**; **0** lost/duplicated prompts or drained notices; 2-min Switch-Back Undo **< 5%**; **0** Anthropic/Antigravity/delegated-child auto-switches |
| **Slice 3a — Same-Machine OVH `claude-code` auto-switch (`C1`–`C10`)** | Enables `sessions.supervisor_claude_switch_enabled = true` **strictly where no runtime Machine change is needed** (same-Machine OVH `claude-code` inbound & dormant 0-byte outbound); Rust `C1`–`C10` (1 switch per fresh observation, fair FIFO, 60 s spacing, 6/h, `≤ 75%`/`≤ 80%` threshold, weak-signal auto-pause without `stops_units`, default+named unification, ACP v2 retry audit) + fake-only `claude_c1`..`claude_c10`. | Slice 2 + **`matrix/claude-account-hold`** + **Hub Sunset Stages 4 & 8** + **P2/P3 (`chg-qrmhf1`)** | All 10 fake-only `claude_c1`..`claude_c10` & Stage 4 fake-OVH checks 100% green (**0** extra usage polls, byte-identical `PassthroughBaseline`, **0** waves, **0** direct/multi-hop Claude rotation, **0** bytes on outbound); **0** account warnings |
| **Slice 3b — Cross-Machine Hawk/Falcon ↔ OVH advance protocol** | Dedicated dual-journal cross-Machine advance protocol (source retirement proof, destination journal admission, recovery fault injection, separate OVH Machine release if needed). | Slice 3a + cross-Machine protocol spec & Machine release acceptance | Fault-injected cross-Machine handoffs pass with **0** split-brain journals and byte-identical OVH `PassthroughBaseline` |
| **Slice 4 — Missing completion evidence & unhandled finished work** | Adds trusted acceptance & result-consumption projection in Core + `missing_evidence.ts` and `unhandled_work.ts` Pack rules graduating `record_only` → `Suggest` → `EscalateOnce` (and later bounded non-Claude `RequestFollowUp`). | Slice 1/2 + Core acceptance/result-consumption projection | ≥ 90% actionable precision on Suggest; zero false nudges on waiting/done turns |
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
Stage 8 Claude), `supervisor:<session_id>` is created only via explicit
`component_turn("session-supervisor", ...)`, observes existing Controller state
and cached usage one way via rebuildable `SupervisionSnapshot`s (leaving
missing facts `unknown`, zero prose parsing), and emits `Suggest` or one
deduplicated `EscalateOnce` through a dedicated prompt-free Rust notification
producer keyed by `(owner, causeId, causeEpoch)` with live `input_still_waits()`
verification before push. Zero commands enter the Hub and no two-database
commit protocol is added. After Stage 7/8, commands flow natively over K1 with
multi-fact `expectedFacts` revalidation and restart-stable causal `actionId`
(excluding runtime `homeEpoch`) persisted for the work's lifetime.

- Verified-by: manual:planned for Slice 1/2 — lag/restart snapshot rebuild tests, 12-session single-notification & ended-hold suppression tests, restart-stable `actionId` tests, and Hub→Actor move generation-fencing tests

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
Rust enforces `C1`–`C10` independently of any Pack or model: same-Machine OVH
`claude-code` path only with byte-identical `PassthroughBaseline` and zero
fallback route (`C1`; cross-Machine Hawk/Falcon↔OVH is separate Slice 3b);
exact-once delivery of one bound owner queue item only when proven unsent (`C2`);
shared per-account `AccountSwitchGate` unifying default and named bindings,
unchanged concurrency, fair FIFO queue, 1-at-a-time ≥ 60 s spacing, ≤ 6/h,
≥ 60 s post-reset/restart/release quiet window (`C3`); clear auth/verification/
suspension/policy holds whole account while weak signals (unexplained 429, 2
refusals) pause only new automatic inbound switches without stopping units or
blocking owner prompts (`C4`); cached collector admission thresholds (`≤ 75%`
5h, `≤ 80%` 7d, `!stale`, unexpired, ≤ 10 m) with **at most 1 auto-switch per
fresh observation** and 0 extra polls (`C5`); zero direct or multi-hop
Claude→Claude rotation tracked on Rust root work (`C6`); dormant 0-byte
outbound switch-away via local Rust digest (`C7`); safety refusals never
retried, moved or leaked into handover digests (`C8`); Supervisor-written
prompts/retries/adviser OFF on Claude (`C9`); and migration gate / irreversible
`machine_advanced` settlement / fail-closed Pack boundary (`C10`).

- Verified-by: manual:planned for Slice 3a — fake-only Rust test suite `claude_c1`..`claude_c10` (zero live Anthropic traffic) and Stage 4 fake-OVH `PassthroughBaseline` check

### ADDED req-ap5w05: Automatic provider switching starts with dormant owner-interactive sessions and binds one owner prompt at most once

`RequestAdvance` runs as its own owner-granted automatic operation (requiring
explicit `(agent_id, revision)` and target `agent_initiated_use`, amending
`chg-dn35k8` #16/#19) on an explicit non-Anthropic/non-Antigravity allowlist
first (Slice 2), executes only on dormant owner-interactive sessions (delegated
and orchestrated children stay non-switchable under `chg-dn35k8`/`chg-y04py9`
until separately amended), binds to one immutable owner queue item (never
draining subsequent notices), retains unclaimed queue, S3 work, approvals and
drafts, attaches a ≤ 10 KiB local Turn-0 digest excluding refused turns,
enforces Rust anti-flapping caps (3/30 m, 5/2 h) and capability-band floors,
writes an S1-compatible `agent_switched` marker and always allows manual Switch
Back and Pin. Antigravity stays bound by `req-zvd62w` and `req-9d9b13`.

- Verified-by: manual:planned for Slice 2 — queue-head edit/reorder refusal tests, `agent_initiated_use` tests, `machine_advanced` revoke-settlement tests, anti-flap fuzzing and Antigravity refusal tests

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

1. **Claude admission threshold & pacing defaults (`C3`, `C5`):** Accept the
   `[ASSUMPTION]` defaults of **`≤ 75%` 5-hour / `≤ 80%` weekly** admission
   thresholds, **at most 1 automatic inbound switch per fresh 5-min usage
   observation**, and **≥ 60 s spacing, max 6/hour (60 s quiet window)**?
   *Recommendation:* Accept these owner-tunable defaults, which prevents
   out-of-date bursts against Claude's short window at the trade-off that a
   4–6 session failover takes ~20–30 minutes across regular collector cycles.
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
