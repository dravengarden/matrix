# General optional session Supervisor and automatic provider switching

## Context & Decision

This specification defines **Supervisor** — an optional per-session policy
actor (**component:** `session-supervisor`, **actor:** `supervisor:<session_id>`,
UI: **Supervisor** / **Supervisor Profile** `sp-…`, no aliases) — with
**automatic Provider switching** as its primary capability. Matrix's existing
worker lifetime component (`src/supervisor.rs`) is called **process supervisor**
throughout.

- **Split ownership & zero-impact Pack failure:** Each opted-in session gets
  one lazy TypeScript Pack actor (`workerd` pool). Rust `session:<id>` owns all
  facts, dormancy, transcript, work leases, immutable `rust_floor`, hard
  budgets, attempt counters and execution; Rust `AccountSwitchGate` owns
  canonical outage deduplication, fair FIFO, spacing, headroom, holds, global
  anti-rotation and switch reservations. A missing, stopped, crashed or
  timed-out Pack emits **zero** Supervisor actions — the session runs
  identically to Supervisor off.
- **One-way Hub observation → native K1 after Stage 7/8:** Hub-owned sessions
  are observed one way only via rebuildable snapshots (`Suggest` + deduplicated
  `EscalateOnce`, zero Hub writes, no two-DB commit). Automatic switching runs
  over K1 once sessions move to `session:<id>` (Stage 7 non-Claude; Stage 8
  Claude after Stage 4).
- **All vendors incl. Antigravity; staged scope:** Supervisor decides switching
  across **every admitted vendor including Antigravity** (amending `req-zvd62w`
  & `req-9d9b13`; same-vendor account rotation stays forbidden everywhere).
  Slice 2 activates single-slot switching for **owner-interactive sessions** on
  admitted non-Anthropic vendors (`codex`, admitted `named_only` `antigravity`,
  owner-listed `deepseek-harness` / `matrix-pi-{deepseek,openai,gemini}`);
  Slice 3a adds same-Machine Studio `claude-code` (`C1`–`C10`); Slice 3b adds
  Workshop/Attic ↔ Studio moves. Multi-session group plans enter at **R3a**;
  delegated-child switching and L2 parent escalation defer to a separate
  delegation contract amendment (`chg-dn35k8`, `chg-y04py9` Invariant 3).
- **Supervision tree & Top Supervisor:** Always-on Layer 1 **process
  supervision** stays in Rust Core; optional Layer 2 forms a `one_for_one` tree
  rooted at Owner along authenticated work-ownership links (depth `0..=2`, Rust
  root-work budget). Clear switches settle deterministically (0 LLM tokens);
  ambiguous cases escalate to a configurable plain-API Top Supervisor (default
  **DeepSeek API** `deepseek-flash` + optional secondary plain API) using
  anonymized per-slot facts-only JSON and bounded `wait` + `EscalateOnce`
  fallback. Separate Slice 5 `supervisor.behaviour_eval` stays off until its
  blind offline benchmark passes.

Evidence, Workshop counts, threshold assumptions, citations and cost math live in
[appendix.md](appendix.md).

## Core Invariants

1. **Rust authority ceiling (`NeverGrantableCeiling`), immutable `rust_floor` &
   operation identity:** Hard budgets, attempts, cooldowns, grants, `rust_floor`
   (immutable minimum across L0/L1/L2/L3, rechecked at reservation and commit),
   root-work visited accounts / refused work IDs and consumed `action_id`
   receipts live in Rust. Automatic switching is its own owner-granted
   operation (never inheriting `Input::Trigger == "person"`), binds explicit
   `(agent_id, revision)`, passes `switch_agents` + target `agent_initiated_use`
   and amends `chg-dn35k8` #16/#19. No Pack, MCP caller, parent or L3 may
   approve permissions/elicitations/`docs.present`, sign in/refresh OAuth, spend
   unlisted money, pick unlisted/gated tiers (`Fable`, `Opus Max`,
   `Astra > high`), push/merge/deploy/publish, widen tools/MCP/sandbox/`owns`/
   floors, mutate its own policy/budget/gates, replay uncertain effects, bypass
   `Blocked`/`PolicyViolation`/`Pinned`/`Off` or delete resources.
2. **At-most-once, queue-item & source-outage binding, irreversible boundary:**
   `RequestAdvance` binds **one immutable owner queue item** (`queueItemId`,
   digest, `cmid`, `queueRev`, `Owner`, `not_dispatched`) AND the **active
   source outage** (`outageId`, `sourceCauseId`, `sourceCauseEpoch`,
   `sourceHoldExpiresAtMs`), rechecked at reservation, commit and handoff. If
   the source hold ends before `machine_advance`, cancel cleanly and continue
   on the current agent. Covers only that prompt (never draining notices).
   `planned` cancels on revoke/Pin/Off/source-recovery; once `machine_advanced`,
   reconcile identity/journal forward (revoked targets stay stopped with queue
   intact).
3. **Zero-quota & zero-impact Pack failure:** Deterministic switching, holds,
   wakes and `EscalateOnce` need 0 LLM tokens and work when all models or L3
   are unavailable. A missing, stopped, crashed or timed-out Pack emits **zero**
   Supervisor actions (never `RequestPause`), leaving ordinary Rust dispatch
   and existing holds unchanged.
4. **Anti-flap & owner control:** Rust caps switches per session (3/30 m,
   5/2 h) and root work (1/cause, 2/10 m, 3 cumulative without fresh mandate),
   plus `min_stay` (`≥ 15 m` or `≥ 2` turns `[ASSUMPTION]`) and `pair_cooldown`
   (`≥ 30 m` `[ASSUMPTION]` + post-reset reading). Every decision writes an
   immutable receipt and `agent_switched` marker; owner can Cancel (`planned`),
   Switch Back, Pin, Resume parked plans, or disable globally/per folder/per
   session.
5. **Global anti-rotation & safety-refusal boundaries:** Root work persists
   `visited_accounts_by_custody_family` (`anthropic`, `antigravity`, `openai`,
   `deepseek`, …) across hops/restarts, permanently forbidding direct or
   multi-hop same-custody-family account rotation (`A → B` or `A → X → B`;
   returning to the *same* account `A` after reset is Switch Back). Amended
   `req-zvd62w`/`req-9d9b13` permit cross-vendor switching off/onto admitted
   `named_only` Antigravity while keeping unattended automations and
   `RequestFollowUp` loops forbidden. Safety refusals (`docs/claude-refusals.md`)
   are never retried or moved.
6. **Zero new legacy Hub state:** All Supervisor state lives in `home.sqlite3`
   actors (`supervisor:<session_id>`); zero new `HubInner` fields or legacy
   main-Store tables.

## Switching Strategy, Exhaustive Decision Table & Top Supervisor

### 1. Three Layers, Canonical Outage Identity & Bounded Escalation

| Layer | Owner & Budget | What It Decides & Safe Behaviour |
| --- | --- | --- |
| **L0: Rust Hard Gates** | Rust (`AccountSwitchGate`, `session:<id>`) · **≤ 50 ms** · non-overridable | Pre-filters candidates **per slot** before any Supervisor sees them and re-checks the full policy, source-hold liveness and `rust_floor` on reservation, commit and handoff: `NeverGrantableCeiling`, `switch_agents` + `agent_initiated_use`, bound owner prompt + source outage (`C2`), `AccountState::Ok`, unheld target group, global anti-rotation, `refused_work_ids`, same-Machine placement (pre-Slice 3b), Claude `C1`–`C10`, Antigravity `req-zvd62w`, anti-flap & budget caps. |
| **L1: Session Policy** | `supervisor:<session_id>` Pack · **≤ 500 ms** · 0 LLM tokens | Runs the exhaustive pure policy function below. Missing, crashed or timed-out Pack emits **zero** Supervisor actions (never `RequestPause`): session runs identically to Supervisor off. |
| **L2: Parent Escalation** | **Deferred** to delegated-child amendment (0 ms skip in Slice 2/R2) | **L2a (≤ 2 s, 0 tokens):** `ChildBlocked` to `supervisor:<parent>` Pack for priority or difficulty raise (may only undo an earlier discretionary raise; **never** lowers below `rust_floor`). **L2b (≤ 15 s, opt-in, 1 question, 0 polling):** only if parent is alive, idle, warm (`idle ≤ 5 m`, `IDLE_PARENT_ALERT_AFTER`), non-Claude, non-Antigravity, has quota and unaffected; else 0 ms skip to L3. |
| **L3: Top Supervisor** | Configurable plain API via Rust K2 (`supervisor.strategy_eval`) · **≤ 10 s** primary / **≤ 15 s** with optional secondary · 1 attempt, 0 retries | Default: **DeepSeek API** (`deepseek-flash`, `thinking: disabled`, `json_object`, Service vault `deepseek-api-key-v1` via `src/supply/custody.rs`; optional secondary plain API on primary transport/402/429/5xx/timeout). Called **only** when the exhaustive table returns `escalate_l3` (single-slot in Slice 2; group batch in R3a+). Any error, timeout, budget exhaustion or invalid response falls back deterministically to `RequestPause(wait)` + `EscalateOnce` + **1 bounded durable re-evaluation `Wake`** at `min(source_reset_at_ms, next_utc_budget_day_ms, now + 60 m)` (at most once per interval; owner can also resume/pick manually). |

**One physical outage = one durable identity:** Whether cached usage
(`usage:<provider>:<account>:<window>`) or an enforced control hold
(`acct:<account>:<scope>`) arrives first, Rust `AccountSwitchGate` normalizes
both to one canonical **`outageId`** keyed by `(owner, custody_family,
account_id, normalized_quota_group, reset_bucket_epoch)` (quantizing matched
resets within ±5 m or reusing the active open outage for that `(account_id,
quota_group)` until cleared). Upgrading from cached evidence to an enforced
hold reconciles existing reservations in place and never opens a second
notification, escalation or group plan. In **Slice 2**, coalescing deduplicates
alerts and feeds fair FIFO admission while slots resolve **one by one**;
multi-session **group plans** enter at **R3a** (3 s coalescing window → 1 batch
L3 call).

### 2. Window Aggregation, Filtering & Exhaustive Decision Table

Thresholds without direct Workshop measurement are marked **`[ASSUMPTION]`** and
validated across alternative cutoffs in R0 replay.

1. **Per-candidate window aggregation (scarcest window wins; weekly vetoes
   short surplus):** Each applicable quota window of a candidate is classified:
   - `blocked`: snapshot stale (`> 10 m` Claude; `> 15 m` other `MAX_CACHED_USAGE_AGE_MS`),
     missing/unknown, expired across reset, or below admission headroom
     (**Claude Studio:** `< 25%` 5h or `< 20%` 7d `[ASSUMPTION]`, max 1/observation
     `C5`; **Codex/Antigravity:** `< 20%` `easy`/`routine` per `review-routing.md`,
     `< 30%` `hard` `[ASSUMPTION]`).
   - `scarce_weekly`: weekly window (`≥ 7 d`) with `reset_in > 48 h`
     `[ASSUMPTION]` AND (`remaining < time_left_pct` OR `remaining < 40%`
     `[ASSUMPTION]`).
   - `expiring_surplus`: `remaining > time_left_pct + 15%` `[ASSUMPTION]` AND
     `reset_in ≤ 24 h`, OR 5h window with `remaining ≥ 40%` & `reset_in ≤ 2 h`
     `[ASSUMPTION]`.
   - `on_pace`: passes headroom, neither `scarce_weekly` nor `expiring_surplus`.
   - **Aggregate candidate scarcity = `max_severity(all windows)`** under
     `blocked > scarce_weekly > on_pace > expiring_surplus`. Thus a `T3` account
     with `5h = 50% (1h reset)` + `7d = 25% (5d left)` aggregates to
     **`scarce_weekly`**, strictly vetoing any short-window surplus exception.
     Owner-listed pay-per-use API targets with USD budget remaining carry
     scarcity **`paid_api`**.
2. **Tiers & per-slot admissible set:** From `models/routing.json` +
   `models/targets.toml`: **`T1` (`easy`)**, **`T2` (`routine`)**, **`T3`
   (`hard`)**; **`T4` (`fable-*`, `opus:max`, `astra > high`) is excluded at
   L0**. Rust derives `rust_floor = max(preset_effort_tier, declared_risk_tier,
   risk_toml_path_tier)` (struggle guard: `≥ 2` failures or `> 15` turns raises
   `easy → routine`; unknown/unmapped defaults to `same_tier` and fails closed
   if unmapped). Below-floor candidates are excluded from automatic switching
   (shown only in `Suggest`). Surviving candidates (`tier ≥ required_tier(D)`)
   partition into 4 exact pool classes:
   - **`none_admissible`:** 0 candidates at `tier ≥ required_tier(D)`
     (`downgrade_blocked` if below-floor candidates exist, else `all_exhausted`).
   - **`cheap_exact_or_surplus`:** ≥ 1 candidate is `on_pace`/`expiring_surplus`
     at `tier == D`, OR `easy` with `on_pace`/`expiring_surplus` `T2`, OR
     `easy`/`routine` with `expiring_surplus` `T3` (after weekly veto!).
   - **`scarce_exact`:** No `cheap_exact_or_surplus`; ≥ 1 candidate at
     `tier == D` with scarcity in `{scarce_weekly, paid_api}`.
   - **`scarce_overprovisioned`:** Neither above; ≥ 1 candidate at `tier > D`
     with scarcity in `{scarce_weekly, paid_api}` (`easy` + scarce `T2`/`T3`;
     `routine` + scarce `T3`).
   - **Deterministic rank & tie cutoff:** Rank within the winning pool by
     `(scarcity_rank ASC, tier_overshoot ASC, -min_remaining_pct ASC,
     reset_in_ms ASC, agent_id ASC)`. `close_tie` holds iff top two distinct
     custody-family candidates share `(scarcity_rank, tier_overshoot)` within
     `≤ 10%` remaining `[ASSUMPTION]`, OR both `scarce_weekly` and `paid_api`
     compete in the winning scarce bucket.
3. **Wait zones (mutually exclusive & exhaustive):** With
   `warm_across_reset = (context_used ≥ 80k) && (idle + reset_in ≤ cache_ttl)`
   (`80k` & TTLs `60 m` Claude/Antigravity, `240 m` Codex per
   `context-rollover.md` & `cache-and-telemetry.json`):
   - **`wait_short`:** background `reset ≤ 60 m` `[ASSUMPTION]`; OR interactive
     warm-across-reset `reset ≤ 45 m` `[ASSUMPTION]`; OR interactive cold/small
     `reset ≤ 15 m` `[ASSUMPTION]`.
   - **`grey_warm`:** interactive warm-across-reset with `45 m < reset ≤ min(60 m,
     cache_ttl - idle)` (up to `120 m` `[ASSUMPTION]` on Codex).
   - **`grey_cold`:** interactive cold/small with `15 m < reset ≤ 60 m`
     `[ASSUMPTION]`.
   - **`switch_long`:** unknown reset (`DEFAULT_RATE_LIMIT_MS = 1 h`) or any
     `reset` beyond the windows above.
4. **Exhaustive Decision Table (implemented as ONE pure function; every
   combination maps to exactly 1 outcome):**

| `WaitZone` | `none_admissible` | `cheap_exact_or_surplus` | `scarce_exact` | `scarce_overprovisioned` |
| --- | --- | --- | --- | --- |
| **`wait_short`** | `wait` | `wait` | `wait` | `wait` |
| **`grey_warm`** | `wait` | `escalate_l3` | `wait` | `wait` |
| **`grey_cold`** | `wait` | `clear_winner`: `switch(c1)`<br>`close_tie`: `escalate_l3` | `escalate_l3` | `wait` |
| **`switch_long`** | `pause_ask` (`downgrade_blocked` \| `all_exhausted`) | `switch(c1)` (0 LLM) | `clear_winner`: `switch(c1)`<br>`close_tie`: `escalate_l3` | `easy` + scarce `T3`: `reset ≤ 4 h` `[ASSUMPTION]` → `wait`, else `pause_ask(scarce_strong_blocked)`.<br>`easy` + scarce `T2` or `routine` + scarce `T3`: `reset ≤ 4 h` `[ASSUMPTION]` → `wait`, else `escalate_l3`. |

5. **Hysteresis & once-only return:** Hard flap caps (`3/30 m`, `5/2 h`; root
   work `2/10 m`, `3` cumulative) override `switch` → `pause_ask(flap_cap)`.
   Optional switches require `min_stay` (`≥ 15 m` or `≥ 2` turns `[ASSUMPTION]`);
   returning `B → A` requires `pair_cooldown` (`≥ 30 m` `[ASSUMPTION]` +
   `reset_A < observed_at_ms ≤ now_ms`, refusing unknown `reset_A` or any
   future observation). Switch-back is evaluated **at most once** per
   `outageId` at a dormant turn boundary (default **`manual`** chip; opt-in
   `auto_when_better` returns once when `min_stay` passed, destination is cold/
   paid-API/lower-preference and original passes fresh admission).

### 3. Top Supervisor Facts-Only Contract, Accountability & Rollout (`R0`–`R3`)

- **Anonymized per-slot wire & strict response check:** Rust maps every real
  `session_id`, `account_id`, `agent_id` and path to ephemeral per-call tokens
  (`slot_1`, `cand_1`) with structured facts only (**≤ 6 slots/request**,
  **≤ 4 KiB/request** — larger outages split across sequential requests and
  never silently drop slots; `max_tokens` scales with slot count and is priced
  into the budget; **zero** prompts, code, transcripts, credentials or account
  names; closed `custody_family` allowlist validated before serializing). Each
  slot carries its own Rust-built **`allowedCandidateTokens[]`** (excluding
  below-floor, `T4`, and scarce/paid `T3` for `easy`). The strict response
  validator requires a live `recheckSlotPolicy` callback and tick-wide
  `priorAcceptedAssignments` (seeding counters and `acceptedSoFar` from L1
  switches and earlier split replies, returning updated `acceptedAssignments`
  for the next batch), enforces cross-slot/cross-batch shared limits (**≤ 1**
  Claude assignment per `(account, observation)` and per-account headroom caps
  across the entire tick), re-checks `rust_floor` and `easy` scarce-`T3` exclusion, rejects malformed/
  empty/whitespace JSON, unknown/duplicate `slotToken`, out-of-set candidates,
  invalid `reason_code` (strictly `[a-z0-9_]{1,64}`) or out-of-range
  `confidence`, and treats **omitted slots** as **`wait`**. Rust revalidates full policy, `rust_floor`, source-hold liveness and L0 gates
  before every reservation. L3 has zero write tools, cannot alter policy/
  budget/gates, enforces Rust caps (`$0.02/day` host, `2 calls/day/session`),
  and records immutable receipts (owner Cancel, Switch Back & Pin, manual
  Resume).
- **Staged rollout & calibration gates:**
  - **R0 → R1 (Offline replay, facts-only, ≤ $0.02 DeepSeek cost):** All Workshop
    historical quota/hold windows + **≥ 50 pre-labelled scenarios** (expected
    answers written BEFORE running the policy, including boundary cases around
    every `[ASSUMPTION]`) comparing default vs alternative threshold profiles
    on standstill delay, scarce-quota consumption and subsequent exhaustion.
    Exit: **0** gate/rotation/downgrade/Claude violations; **100%** exhaustive
    table & strict-parser pass; L1 resolves **≥ 80%** clear cases with 0 LLM
    calls; L3 **≥ 95%** agreement on ambiguous cases, **0** catastrophic picks,
    p95 ≤ 10 s.
  - **R1 → R2 (Live `Suggest`, ≥ 7 d or ≥ 20 confirmed quota events):** 0 Pack
    throws; 0 false-positive suggestions on unheld/active turns; ≥ 85% owner
    agreement (≤ 15% override).
  - **R2 → R3 (Slice 2 low-risk single-slot auto-switch on owner-interactive
    `easy`/`routine` non-Anthropic incl. Antigravity; ≥ 14 d or ≥ 25 switches):**
    0 lost/duplicated prompts or drained notices; 0 same-vendor rotations;
    median standstill **< 15 s**; 2-min Switch-Back Undo **< 5%**; L3 spend
    **≤ $0.02/day**.
  - **R3a (hard `T3` + multi-session group plans, non-Anthropic):** requires R2
    green. **R3b (same-Machine Studio `claude-code`, Slice 3a):** requires R2 +
    `matrix/claude-account-hold` + Hub Sunset Stages 4 & 8 + 100% pass on
    fake-only `claude_c1`..`claude_c10`.

## Claude Account Protection & Strict Admission (`C1`–`C10`)

Leaving Claude account use unchanged ranks **strictly above availability, speed
and convenience**, while allowing owner-listed Studio `claude-code` as an automatic
switch target once Hub Sunset Stage 4 passes (consuming prerequisite
`matrix/claude-account-hold`). Numeric pacing/headroom bounds are explicit
`[ASSUMPTION]`s; Matrix never disguises requests or rotates accounts.

| ID | Rust Enforcer | Hard Invariant | Fake-Only Test (Zero Live Anthropic Traffic) |
| --- | --- | --- | --- |
| **C1** | `PassthroughBaseline`, `native_admission.rs`, `AccountSwitchGate` | **Existing Studio `claude-code` path only; zero fallback route:** Target ONLY `claude-code` on Studio with byte-identical worker, launch, credentials, `NoInet6Sockets`, `StaticIpv4`, `NativePassthrough`, `NativeOwned` and identity (`req-ev1a05`, `req-hs7a06`). Studio offline or `egress_facts > 90 s` → skip Claude, zero alternate route. | `claude_c1_ovh_path_and_baseline_only`: diff `EnsureSession` wire frame vs hand-started fake Studio session → byte-identical; fake Studio offline or non-Studio route → `refused(claude_ovh_required)`, 0 frames. |
| **C2** | `session:<id>`, `native_admission.rs`, `scheduler.rs` | **Exact-once bound owner prompt & active source outage; zero probes/uncertain resends:** Bind switch to 1 immutable owner queue item (`queueItemId`, digest, `cmid`, `queueRev`, `Owner`, `not_dispatched`) AND live source `outageId`/`sourceCauseEpoch`. Recheck at reservation, commit, handoff; cancel if source hold ended pre-advance. Send ONLY that prompt + local digest once; zero probes, warm-ups or resends of `MayHaveSent`/`AbandonedUnknown`/`session_delivery_hold`/trailing `Busy -> Running`. | `claude_c2_exact_once_waiting_prompt_no_probes_or_uncertain_resend`: pre-dispatch failure delivers bound owner prompt once; queue edit/reorder, source-hold expiry during wait, post-`reserve_for_write` drop, trailing `Busy -> Running` and probe all refused/cancelled with 0 frames. |
| **C3** | `AccountSwitchGate` | **One shared per-account gate, unchanged concurrency, 1-at-a-time FIFO (zero waves):** Unifies default and named bindings (`controls.rs:governed`). Concurrency never increases (never unbounded `Concurrent`). Multi-session failovers/resets/restarts/hold-releases wait in **1 fair FIFO queue**, admit **1 at a time**, spaced **≥ 60 s**, **≤ 6/60 m**, **≤ 20/24 h**, after a **≥ 60 s quiet window** (`[ASSUMPTION]`). | `claude_c3_shared_gate_fifo_pacing_and_no_waves`: 12 simultaneous failovers + reset/restart/hold-release → strict FIFO, concurrency ≤ baseline, 0 switches in 60 s quiet window, ≥ 60 s spacing, 7th/h waits. |
| **C4** | `provider_account_controls`, `matrix/claude-account-hold`, `AccountSwitchGate` | **Clear rejection holds account; weak signals only auto-pause inbound:** Clear login/auth rejection, verification, suspension or policy notice locks whole account (`stops_units`, person-only release). Weak signals (unexplained 429, usage mismatch, 2 independent safety refusals) **only pause new auto-inbound switches** + tell owner (never `stops_units`, never block owner prompts; person clears). Ordinary `RateLimited(resetsAt)` skips Claude. | `claude_c4_clear_hold_vs_weak_auto_pause_and_ordinary_quota`: clear auth/verification holds whole account; unexplained 429 or 2 refusals pause auto-inbound only while running units & manual prompts continue; ordinary `RateLimited` skips. |
| **C5** | `AccountSwitchGate`, cached `claude-code` collector | **Admission threshold & ≤ 1 auto-switch per fresh observation (0 extra polls):** Requires cached collector snapshot present, `!stale`, unexpired across resets, **≤ 10 m** old, **`five_hour ≤ 75%`** & **`seven_day`/scoped `≤ 80%`** (`[ASSUMPTION]`; verified `not_applicable` ≠ `unknown`, which fails closed). **At most 1 auto-inbound switch per fresh successful observation** (0 extra polls). | `claude_c5_admission_threshold_one_per_observation_zero_extra_polls`: 76% 5h, 81% 7d, 11 m / post-reset, `stale:true`, unknown → skipped with 0 extra polls; 74%/79% admits 1st, holds 2nd until next poll; `not_applicable` 5h + 7d ≤ 80% admitted. |
| **C6** | `session:<id>`, `AccountSwitchGate` | **Zero direct or multi-hop Claude→Claude rotation:** Root-work `visited_accounts_by_custody_family` persists across restarts, refusing `Claude A → Claude B` and `Claude A → Codex → Claude B`. | `claude_c6_forbids_direct_and_multihop_claude_rotation`: direct & multi-hop rotation across restart return `refused(vendor_account_rotation_forbidden)`, 0 frames to `Claude B`. |
| **C7** | `session:<id>`, `session_context_digest.rs`, `AccountSwitchGate` | **Dormant outbound switch-away sends 0 bytes to Claude:** Requires confirmed dormancy (running turn / trailing `Busy -> Running` untouched), `custody_family != "anthropic"` (e.g. Codex or admitted Antigravity under amended `req-zvd62w`), zero refusal hold (`C8`), and local Rust digest with 0 RPCs to Claude. | `claude_c7_outbound_switch_away_zero_claude_traffic`: running untouched until `EndTurn`; dormant moves to fake Codex/Antigravity via local digest with **0 bytes / 0 RPCs** on fake Anthropic transport. |
| **C8** | `session:<id>`, `session_context_digest.rs`, `AccountSwitchGate` | **Safety refusals never retry, move or leak into digests:** On `StopReason::Refusal` or safety flag, persist refused work IDs on root work, forbid retries/cross-Provider moves, **exclude refused requests/partial replies from `session_context_digest.rs`**, and on 2 independent refusals auto-pause inbound only (`C4`). | `claude_c8_safety_refusal_never_retries_moves_or_leaks_digest`: refused work cannot auto-move; digest omits refused request/reply; 2nd refusal pauses auto-inbound only. |
| **C9** | `session:<id>`, `scheduler.rs`, `AccountSwitchGate` | **Supervisor prompts/retries/`behaviour_eval` OFF on Claude:** Reject every Supervisor `RequestFollowUp`, `RequestRollover`, restart and `supervisor.behaviour_eval` targeting Claude; audit ACP v2 retries. *(Facts-only L3 `supervisor.strategy_eval` sends 0 bytes to Anthropic and 0 prompts to any session, so it may arbitrate switches strictly under `C1`–`C10`.)* | `claude_c9_forbids_supervisor_generated_prompts_and_retries`: hostile Pack emits `RequestFollowUp`, `RequestRollover`, restart & `supervisor.behaviour_eval` → all refused, 0 frames; `strategy_eval` sends 0 bytes to Anthropic. |
| **C10** | `session:<id>`, `src/config.rs`, `AccountSwitchGate` | **Migration gate, irreversible settlement, kill switch & zero-impact Pack failure:** Gated behind `sessions.supervisor_claude_switch_enabled = false` until Stage 4 passes. Revoke/Pin/Off/source-recovery cancels `planned`; once `machine_advanced`, settle identity/journal forward with target stopped & queue intact. Crashed Pack or malformed JSON emits **zero** Supervisor actions (session runs as if Supervisor off). | `claude_c10_migration_gate_advance_settlement_and_fail_closed`: flag off blocks switches; revoke at `planned` cancels; revoke after `machine_advanced` settles with target stopped & queue intact; crashed fake `workerd` + garbage JSON → 0 mutations, 0 frames, normal dispatch untouched. |

## Actor Message, Command & Consistency Contract

Reuses `Actor`, `Log`, `Message`, `Wake`, `Effect`, `Object` (`chg-zvd8v2`) and
`observability/signal-codes.toml` (`req-fs2rgm`); zero new Actor ABI primitives.

| Payload / Effect | Direction | Key Fields & Semantics |
| --- | --- | --- |
| `supervisor.attach` / `.config` | Owner ingress → `supervisor:<id>` | Explicit `component_turn("session-supervisor", ...)` init (`enabled`, `ownerGen`, `snapshot`; Slice 2+ adds `profileId`, `profileRev`, `policyRef`). Off sessions create 0 rows. |
| `SupervisionSnapshot` / `FactsChanged` | Hub observer (pre-Stage 7) or `session:<id>` → `supervisor:<id>` | Finite projection (`sessionRef`, `revisions`, `queueHead?`, `outageId?`, `rustFloor`, `difficultyFact`, `workSummary`, `watchedChildren`, `blockers`, `usableAgents`) + registered `signalCode` (`signal-codes.toml`, zero prose parsing). |
| `ChildBlocked` / `ParentGuidance` | `supervisor:<child>` ↔ `supervisor:<parent>` | Deferred to delegated-child amendment. Zero-LLM L2a ledger message (`rootWorkId`, `outageId`, `rustFloor` → optional priority or raise; never lowers below `rustFloor`). |
| `matrix.wake` | Ledger `Wake` → `supervisor:<id>` | `caseId`, `caseGen`, `dueAt` (internal timer: post-reset check, bounded L3 failure re-eval `min(reset, next_budget_day, 60m)`). Never implicit `ScheduleWakeup`. |
| `InterventionRequested` / `Disposition` / `Outcome` | `supervisor:<id>` ↔ `session:<id>` | `actionId`, `caseId`, `expectedFacts` (`incarnation`, `ownerGen`, `clearGen`, `agentNo`, `sessionRev`, `queueRev`, `queueItemId?`, `contentDigest?`, `cmid?`, `outageId?`, `sourceCauseId?`, `sourceCauseEpoch?`, `sourceHoldExpiresAtMs?`, `accountControlRev`, `grantRev`, `workStepId`), `grantRef`, `action`, `decisionReceipt` → `accepted`/`refused`/`stale` & `applied`/`not_applied`/`partial`/`unknown`. |
| `WorkReported` | Child work owner → `session:<parent>` | `rootWorkId`, `workId`, `attempt`, `outcome`, `evidenceRef`, `noticeId` (lands on `session:<parent>`, projected to `supervisor:<parent>` if attached). |
| `supervisor.strategy_eval` | `supervisor:<id>` (Slice 2) / `AccountSwitchGate` (R3a+) → Rust K2 | Configurable Top Supervisor (default DeepSeek API `deepseek-flash` + optional secondary plain API; 10 s / 15 s combined, 1 attempt, 0 retries, $0.02/day cap). Ephemeral-ID facts-only JSON with per-slot `allowedCandidateTokens[]`; strict validator rejects unknown/duplicate slots or out-of-set candidates; omitted slot = `wait`. |
| `supervisor.behaviour_eval` | `supervisor:<id>` → Rust K2 (Slice 5 only) | Class 3 `Unverifiable` (`sends_prompt() == true`, 30 s spaced, 10 s, 1 attempt, non-Claude/non-Antigravity only). Off until 118+118 offline study passes. |

**Closed action set (6 actions; `Noop`/`Wait` internal):** `Suggest` (Slice 1+,
read-only UI card/chip + decision receipt), `EscalateOnce` (Slice 1+, dedicated
prompt-free Rust producer keyed by `(owner, outageId)` with live
`input_still_waits()` re-check, coalescing 12 sessions to 1 alert, 0 replay
pushes), `RequestAdvance` (Slice 2+ all admitted non-Anthropic incl.
Antigravity; Slice 3a+ same-Machine Studio Claude — bound to 1 owner prompt +
active source outage, explicit `(agent_id, revision)`, `switch_agents` +
`agent_initiated_use`, `rust_floor`, L0/policy revalidation, ≤ 10 KiB local
digest excluding refused turns), `RequestFollowUp` (Slice 4+, non-Claude/
non-Antigravity), `RequestRollover` (Slice 4+, non-Claude), and `RequestPause`
(Slice 2+, strictly for Rust-verified blockers — never on Pack failure — with
1 bounded durable `Wake` and manual owner Resume).

**Consistency, lifecycle & Pack upgrades:** `actionId = hash(homeId,
incarnation, rootWorkId, outageId, stepId, slot)` + payload digest (**never**
includes runtime `homeEpoch` `ledger.rs:283`); consumed receipts persist for
work lifetime. Per-source revisions drop stale events; mismatched
`expectedFacts` return `stale` without burning budgets. **Hub → Actor move
(Stage 7/8):** bumps `ownerGen`, re-syncs snapshot while Rust receipts/budgets
move with `session:<id>`. **Fork:** clean slate. **Clear:** bumps `clearGen`.
**Trash/Restore:** atomic idle-only (`req-6d2x7b`), Restore re-validates.
**Delete:** tombstones `supervisor:<id>` (`req-hs7a09`). Pack persists
`(pack_generation, policy_revision, state_schema_version)` with rule-namespaced
`cases[ruleId]`; rollback preserves unknown keys with 0 throws.

## Prioritized Case Table

Rules evaluate **P0 → P3**; at most one mutating action per causal step;
unknown `signalCode` defaults to `EscalateOnce` with zero mutation.

| Priority & Case | Signal & Reliability | Decider | Action & Rust Limit | Claude (`C1`–`C10`) & Antigravity |
| --- | --- | --- | --- | --- |
| **P0: Uncertain turn / delivery / notice** | `MayHaveSent`, `AbandonedUnknown`, `session_delivery_hold`, mid-turn drop, trailing `Busy -> Running` (High) | Core → Person | Fence + `RequestPause(human_required)`; 0 auto-retries/switches | Hard stop (`C2`) |
| **P0: Account blocked / suspended / revoked / auth expired** | `AccountState::{Blocked, Suspended, NeedsAttention, VerificationRequired, LocationUnsupported}`, ACP `-32000`, repeated 401/403 (High) | Core → Person (dormant cross-vendor switch allowed) | Hold account (`stops_units`), 0 login loops; dormant non-refused session may switch cross-vendor (never same-vendor rotation) | Whole-account person-only hold (`C4`, `matrix/claude-account-hold`); blocks inbound; never same-vendor rotation (`C6`); dormant 0-byte outbound (`C7`, `req-zvd62w`) |
| **P0: Provider safety refusal / bad input** | `StopReason::Refusal`, safety flag, `400 INVALID_ARGUMENT` (High) | Core → Person | Hold session, persist refused work ID, exclude from digest, 0 retries/moves | Hard stop (`C8`); 2 independent Claude refusals auto-pause inbound only (`C4`) |
| **P0: Owner Stop / Pause / Pin / Budget / Deadline** | Owner command, Rust root-work budget or `deadline_at_ms` (High) | Core | Cancel `planned`; if `machine_advanced`, settle forward with target stopped & queue intact (`C10`) | Compliant (`C9`, `C10`) |
| **P0: Permission / elicitation / `docs.present` pending** | Pending request ID / approval ledger (High) | Human (Sup reminds) | Wait; existing 2 m reminder (`MAX_REMINDERS=3`); 0 auto-approvals | Compliant (`C2`, `C9`) |
| **P1: Quota exhausted (ordinary, known/unknown reset)** | Confirmed `QuotaHolds` & fresh cached usage (canonical `outageId`; missing stays `unknown`, zero prose parsing); Slice 2+ normalizes Codex (High) | L0 Rust gates → L1 exhaustive table → L3 Top Supervisor on `escalate_l3` | Slice 1: `Suggest` + `EscalateOnce`. Slice 2/3a: exhaustive table → `wait`, `RequestAdvance` (bound prompt + active outage, 3/30 m, 5/2 h), or `RequestPause` + `EscalateOnce` + bounded `Wake` | **All vendors incl. Antigravity** (Slice 2, amended `req-zvd62w`/`req-9d9b13`, 0-byte outbound, admitted `named_only` inbound, 0 intra-vendor rotation). **Studio `claude-code`** (Slice 3a, same-Machine): `C1`–`C10` |
| **P1: Delegated executor waiting on confirmed hold (≥ 10 m)** | Opted-in parent's authenticated `peer_watch` blocked ≥ 10 m (High) | L1 parent observes | Slice 1 (Case 2): parent work view + `EscalateOnce`; never wakes idle/Claude parent or switches child | Compliant (`C1`–`C10`) |
| **P1: Rate limit (429), overload (529/503) & model retired** | Structured 429 / `provider-overloaded` / `model_retired` (Med–High) | Core + L1/L3 | Ordinary 429 → exhaustive table; 3 overload/10 m → 5–30 m circuit + dormant switch; retired → same-tier `RequestAdvance` or `EscalateOnce` | Unexplained Claude 429 auto-pauses inbound only (`C4`); zero same-vendor rotation (`C6`) |
| **P1: No slot / crash loop / Machine offline / disk-mem / disconnect** | `capacity_waiters`, `crashed_drain`, `machine_control`, `HostResources` (High) | Always-on Core | Core owns drain, replay (≤ 180 s), slot wait & crash circuit; Sup only `EscalateOnce` on deadline breach (never restarts workers) | Studio offline → 0 fallback (`C1`); 60 s quiet window (`C3`); 0 restarts (`C9`) |
| **P2: Unhandled finished work / child gone / context limit** | S3 `peer_notices`, `WorkSummary`, `provider-context-limit`, `compaction_update.failed` (High) | Core + L1 | Slice 4: `Suggest` / `EscalateOnce`; `RequestRollover` (max 1/15 m, non-Claude) | `Suggest` only on Claude (`C9`) |
| **P3: Missing completion evidence / normal `EndTurn` study** | Contract `STATUS: done` missing receipt (High) vs unstructured `EndTurn` (118 Workshop samples, Low) | L1 (Slice 4) / `behaviour_eval` study (Slice 5) | Slice 4: `Suggest`/`EscalateOnce` (later ≤ 1 non-Claude/non-Antigravity `RequestFollowUp`). Normal `EndTurn` stays offline study until ≥ 95% precision & 0 false decision-wait continues | Permanently off on Claude (`C9`) & Antigravity (`req-9d9b13`) |

**Out of scope:** Host OS/NixOS/disk repair, OAuth login/CAPTCHA, approving
permissions/spend/pushes/deploys, editing files/git, mutating safety/Studio
floors, rewriting prompts after refusals, cross-owner actions, and mid-stream
RPC replay (**process supervisor** & runtime). **Existing mechanisms:** keep in
Rust Core (**process supervisor**, `crashed_drain`, `QuotaHolds`,
`notification_intents`, S3 `peer_watches`/`peer_notices`, `context_rollover`,
`automations`, `workflows`, `ScheduleWakeup`, `EXECUTOR_CONTRACT_V4`); absorb
reminder thresholds (post-Stage 9), Codex `delegation_goal` (Slice 4+), and
`superagent` (Slice 5). Multi-vendor `swarm:<id>` attaches optional
`supervisor:<session_id>` per member.

## Implementation Slices & Shortest Safe Path to Automatic Switching

1. **Shipped (`main` + Slice 1 on `matrix/sess-yhkc8sgk`):** S1, S3 core,
   `notification_intents`, `signal-codes.toml`, and Slice 1 observation-only
   Supervisor (with fact-digest ledger dedupe & bounded failure backoff).
2. **Minimum for Slice 2 (single-slot owner-interactive auto-switch across all
   admitted non-Anthropic vendors incl. Antigravity):** `MODIFIED req-zvd62w` &
   `req-9d9b13`, `chg-dn35k8` #16/#19 amendment, Hub Sunset Stages 1–7 + backup
   verification (incl. transitive Stages 3–5), ledger-native S2 bound to 1
   owner prompt + active source outage + S3 interop + S1 Machine compat,
   normalized Codex quota signals, Rust `AccountSwitchGate` (canonical
   `outageId`, FIFO, global anti-rotation, `rust_floor`), exhaustive pure
   policy + single-slot L3 `supervisor.strategy_eval`, and **R0** replay pass.
   *(Multi-session group plans defer to R3a; L2 parent escalation defers to the
   delegated-child amendment.)*
3. **Minimum for Slice 3a (same-Machine Studio `claude-code`):** `matrix/claude-account-hold`
   + Hub Sunset Stages 4 & 8 + Rust `C1`–`C10` + R2 green. **Slice 3b:**
   separate Workshop/Attic ↔ Studio dual-journal cross-Machine protocol.

| Slice | Scope & Owned Paths | Entry Conditions | Success Measurement |
| --- | --- | --- | --- |
| **Slice 1 [SHIPPED]** | `session-supervisor` Pack, per-session opt-in (off by default) + global kill switch, one-way observer with fact-digest ledger dedupe & bounded failure backoff, Cases 1 & 2, prompt-free `EscalateOnce`, Desktop/Phone UI + Storybook. | None (`b6a9099b2`); 0 Hub writes; 0 worker/Studio edits | 0 Pack throws; 100 unchanged obs → 1 ledger turn; 12 sessions → 1 alert; 0 replay pushes |
| **Slice 2 — Single-slot Non-Anthropic Auto-Switch (incl. Antigravity)** | Explicit non-Anthropic allowlist (`codex`, admitted `named_only` `antigravity`, owner-listed `deepseek-harness` / `matrix-pi-{deepseek,openai,gemini}`; excludes ALL Anthropic), folder defaults + Profiles (`sp-…`), Rust `AccountSwitchGate` + canonical `outageId` + FIFO + `visited_accounts_by_custody_family` + `refused_work_ids` + `rust_floor`, exhaustive pure Pack policy (`strategy.ts`), single-slot L3 `supervisor.strategy_eval` (DeepSeek API + optional secondary, ephemeral-ID per-slot admissible sets, $0.02/day cap, bounded re-eval `Wake`), R0 replay + threshold comparison, ledger-native S2 bound to 1 prompt + source outage, digest refusal exclusion, `machine_advanced` settlement, decision receipts + Cancel / Switch Back / Resume / Pin UI. *(No group plans or L2 yet.)* | Slice 1 + `MODIFIED req-zvd62w`/`req-9d9b13` + Hub Sunset Stages 1–7 + backup verification + ledger-native S2 + S3 interop + S1 Machine compat + **R0** pass | R0→R1→R2 pass: 0 gate/rotation/downgrade violations; 100% exhaustive table & strict parser; L1 ≥ 80% clear cases; R2 standstill **< 15 s**, 0 lost/duplicated prompts, 2-m Undo **< 5%**, L3 **≤ $0.02/day** |
| **Slice 3a — Same-Machine Studio `claude-code` (`C1`–`C10`) & R3a Group Plans** | R3a adds multi-session 3 s coalesced batch L3 group plans (`slots[]` per-slot validation) & `hard (T3)` auto-switch on non-Anthropic. R3b enables `sessions.supervisor_claude_switch_enabled = true` strictly for same-Machine Studio `claude-code` under Rust `C1`–`C10`. | Slice 2 (**R2** green); R3b also needs `matrix/claude-account-hold` + Stages 4 & 8 + P2/P3 (`chg-qrmhf1`) | All 10 fake-only `claude_c1`..`claude_c10` & Stage 4 fake-Studio checks green (0 extra polls, byte-identical `PassthroughBaseline`, 0 waves, 0 rotation, 0 outbound bytes); 0 account warnings |
| **Slice 3b — Cross-Machine Workshop/Attic ↔ Studio protocol** | Dual-journal cross-Machine advance protocol (source retirement proof, destination admission, fault injection, independent Studio release if needed). | Slice 3a + cross-Machine spec & Machine acceptance | Fault-injected handoffs pass with 0 split-brain journals & byte-identical Studio baseline |
| **Slice 4 — Missing completion evidence & unhandled work** | Core acceptance/result-consumption projection + `missing_evidence.ts` & `unhandled_work.ts` graduating `record_only` → `Suggest` → `EscalateOnce` (later ≤ 1 non-Claude/non-Antigravity `RequestFollowUp`). | Slice 1/2 + Core projection | ≥ 90% actionable Suggest precision; 0 false nudges on waiting/done turns |
| **Slice 5 — Behaviour study (`behaviour_eval`), delegated-child L2 & `superagent` retirement** | 118+118 blind offline study on `deepseek-flash` before opt-in `supervisor.behaviour_eval` (non-Claude/non-Antigravity) + retire `server/superagent/`. Separate delegated-child contract amendment enables L2a/L2b & delegated switching. | Slice 4 + offline study pass + owner opt-in | Offline: ≥ 95% precision, 0 false decision-wait continues, ≥ +10 pp over baseline, ≥ 98% valid JSON; ≤ $0.02/day |

## Delta

### ADDED req-ap5w01: Optional Supervisor Pack actor is strictly separated from Rust session facts and authority

Each opted-in session runs one lazy TypeScript Pack actor
(`supervisor:<session_id>`, component `session-supervisor`, no aliases) sharing
one `workerd` pool, with zero `HubInner` fields or legacy main-Store tables.
Rust owns facts, immutable `rust_floor` (checked at reservation and commit
across all layers), hard budgets, attempts, global anti-rotation
(`visited_accounts_by_custody_family`), `refused_work_ids`, consumed causal
`actionId` receipts, grants and `NeverGrantableCeiling`. A missing, stopped,
crashed or timed-out Pack emits **zero** Supervisor actions (never
`RequestPause`), leaving `session:<id>` behaving as if Supervisor were off.

- Verified-by: manual:planned for Slice 1/2 — Pack statelessness, hostile-Pack/L3 `rust_floor`/anti-rotation/`NeverGrantableCeiling` tests, and crashed-Pack zero-intervention tests

### ADDED req-ap5w02: Hub-owned sessions are observed one way only; automatic actions flow over K1 after Stage 7/8

Pre-Stage 7/8, `supervisor:<session_id>` starts via explicit
`component_turn("session-supervisor", ...)`, observes Controller state and
cached usage one way via rebuildable `SupervisionSnapshot`s (skipping unchanged
ledger turns via volatile-free fact digests with bounded failure backoff;
unknown stays `unknown`, zero prose parsing), and emits `Suggest` or one
deduplicated `EscalateOnce` keyed by `(owner, outageId)` with live
`input_still_waits()` verification before push. Zero Hub writes and no two-DB
commit protocol. Post-Stage 7/8, K1 commands revalidate multi-fact
`expectedFacts` (incl. active source outage) and persist restart-stable causal
`actionId` (excluding `homeEpoch`) for work lifetime.

- Verified-by: `test:components/server-runtime/src/server/session_supervisor/tests.rs::unchanged_observations_and_get_commit_once_and_fact_change_commits_one_more`
- Verified-by: `test:components/server-runtime/src/server/session_supervisor/tests.rs::twelve_sessions_on_one_account_notify_once_and_restart_replay_ended_hold_notify_none`
- Verified-by: manual:planned for Slice 2 — restart-stable `actionId`, source-hold expiry cancellation, and Hub→Actor move generation-fencing tests

### ADDED req-ap5w03: Single Rust AccountSwitchGate owns canonical outage identity, fair waiting, spacing and reservations

Fair queuing, spacing, headroom, concurrency, canonical outage deduplication
(one physical outage = one durable `outageId` whether cached usage or enforced
hold arrives first, reconciling reservations without duplicate alerts or
escalations) and switch reservations live in Rust `AccountSwitchGate`, never a
second TypeScript scheduler. Slice 2 resolves slots one by one in FIFO order;
R3a adds multi-session group plans without waves or retry amplification (depth
≤ 2 edges, Rust root-work budget).

- Verified-by: manual:planned for Slice 2/3 — usage-to-hold canonical `outageId` reconciliation, 12/16-session FIFO, R3a group-plan and depth-2 anti-amplification tests

### ADDED req-ap5w04: Same-Machine claude-code on its pinned Machine is admitted as an automatic switch target strictly under Rust invariants C1–C10

Consuming `matrix/claude-account-hold` and gated by Stage 4 and
`sessions.supervisor_claude_switch_enabled`, Rust independently enforces
`C1`–`C10`: same-Machine Studio `claude-code` byte-identical `PassthroughBaseline`
only (`C1`; cross-Machine is Slice 3b); exact-once bound owner prompt while
source outage stays active (`C2`); unified default+named FIFO gate, unchanged
concurrency, 1-at-a-time ≥ 60 s, ≤ 6/h, 60 s quiet window (`C3`); clear
rejection holds whole account while weak signals only auto-pause inbound (`C4`);
fresh collector `≤ 75%` 5h / `≤ 80%` 7d, ≤ 10 m, **≤ 1 auto-switch per fresh
observation**, 0 extra polls (`C5`); zero direct/multi-hop Claude→Claude
rotation (`C6`); dormant 0-byte outbound (`C7`); safety refusals excluded from
retries/moves/digests (`C8`); Supervisor prompts/retries/`behaviour_eval` OFF
on Claude while facts-only `strategy_eval` sends 0 bytes to Anthropic (`C9`);
migration gate, irreversible `machine_advanced` settlement and zero-impact Pack
failure (`C10`).

- Verified-by: manual:planned for Slice 3a — fake-only Rust `claude_c1`..`claude_c10` (zero live Anthropic traffic) and Stage 4 fake-Studio `PassthroughBaseline` check

### ADDED req-ap5w05: Automatic switching uses one exhaustive pure policy across all admitted vendors with zero intra-vendor rotation

`RequestAdvance` runs as an owner-granted automatic operation (explicit
`(agent_id, revision)`, `switch_agents` + `agent_initiated_use`, amending
`chg-dn35k8` #16/#19) on dormant owner-interactive sessions across all admitted
non-Anthropic vendors incl. Antigravity in Slice 2 (Studio Claude in Slice 3a;
delegated children after separate contract amendment). Candidate scarcity
aggregates over all windows with the **scarcest window winning** (weekly
scarcity vetoes short-window surplus). After filtering, one pure exhaustive
function maps every `(WaitZone, CandidatePoolClass, TieState)` cell to exactly
one outcome (`wait`, `switch`, `escalate_l3`, `pause_ask`), enforcing
`rust_floor`, blocking scarce `T3` weekly burn on `easy`, binding one owner
prompt + active source outage (cancelling on pre-advance source recovery),
enforcing global multi-hop anti-rotation, hysteresis and once-only manual-default
turn-boundary return.

- Verified-by: `test:contracts/actor-sdk-v1/session-supervisor-pack/strategy.test.ts::exhaustive decision table returns exactly one valid outcome for every input combination`
- Verified-by: manual:planned for Slice 2 — queue-head edit/source-recovery cancellation, `agent_initiated_use`, multi-hop anti-rotation and `machine_advanced` revoke-settlement tests

### ADDED req-ap5w06: Signals reuse signal-codes.toml, rules prioritize P0–P3, and unknown codes default to telling the person

All Supervisor inputs wrap registered `observability/signal-codes.toml` codes
(`req-fs2rgm`), evaluate P0→P3, preserve unknown Pack keys across Blue/Green
upgrades and LKG rollbacks, default unrecognized codes to `EscalateOnce` with
zero mutation, and start behaviour rules with objective missing completion
evidence while keeping "stopped too early" in offline study.

- Verified-by: manual:planned for Slice 1/4 — signal-registry projection, unknown-code escalation, Pack N+1→N rollback and `missing_evidence` fixture tests

### ADDED req-ap5w07: Configurable Top Supervisor (default DeepSeek API) is per-slot validated, facts-only, bounded and rollout-gated

L3 switching arbitration (`supervisor.strategy_eval`) uses a configurable plain
API defaulting to DeepSeek API (`deepseek-flash`, `thinking: disabled`,
`json_object`, Service vault `deepseek-api-key-v1` via `src/supply/custody.rs`,
never Machine credential files) + optional secondary plain API, 10 s / 15 s
timeout, 1 attempt, 0 retries, Rust caps ($0.02/day host, 2 calls/day/session).
Rust sends anonymized ephemeral-ID facts with per-slot
`allowedCandidateTokens[]` (**≤ 6 slots/request**, **≤ 4 KiB**, splitting
larger outages without dropping slots, `max_tokens` scaled with slot count),
requires live `recheckSlotPolicy` with `acceptedSoFar`, enforces cross-slot
Claude/headroom limits, rejects unknown/duplicate slots, out-of-set candidates,
non-`[a-z0-9_]{1,64}` `reason_code` or bad/empty JSON, treats omitted slots as
`wait`, revalidates full policy + `rust_floor` before reservation, writes an
immutable receipt, and on failure parks via `RequestPause(wait)` +
`EscalateOnce` + one bounded durable `Wake` (`min(source_reset,
next_utc_budget_day, 60 m)`, plus manual Resume).
Rollout follows `R0` (Workshop history + ≥ 50 pre-labelled scenarios + threshold
comparison, ≤ $0.02) → `R1` → `R2` → `R3`. Slice 5 `supervisor.behaviour_eval`
stays off until its 118+118 offline study passes.

- Verified-by: `test:contracts/actor-sdk-v1/session-supervisor-pack/top-arbiter.test.ts::strict response validation rejects wrong slot, duplicate slot, unknown candidate, bad JSON and failure responses`
- Verified-by: manual:planned for Slice 2/5 — R0 offline replay with threshold comparison, no-Machine-credential-read, bounded L3 recovery wake, and Slice 5 118+118 study

### MODIFIED req-zvd62w @ sha256:555225ce2d87: Antigravity has a narrow named-account custody contract

The owner chose personal consumer subscriptions only, via the official pinned
native binary, not a Google-supported integration claim. No account sharing,
credential impersonation, or same-vendor/Antigravity account rotation or
alternative-account fallback. Cross-vendor Supervisor switching of a single
bound waiting owner-authored prompt off an exhausted Antigravity account (zero
Antigravity traffic, local digest) or onto an explicitly owner-listed,
Service-admitted, healthy named Antigravity account under `AccountSwitchGate`
is permitted while preserving `named_only` custody and zero intra-vendor
account rotation. The 2026-12-05 owner decision is current: Antigravity is
named-only, permitted admitted portable credentials are held in the account
vault and delivered by scope/generation; an existing verified native profile
may be explicitly promoted to portable custody with a higher generation floor
without replacing the original native session identity. This exception does not
change Claude's native-only custody. Credential renewal uses the applicable
signed contract; quota-only reads are not renewal. The pinned executable must
not auto-update.

Source: `plugins/antigravity/provider.json`,
`components/server-accounts/src/server/provider_accounts/registration.rs`,
`components/server-accounts/src/server/provider_accounts/portable/`,
`components/provider-runtime/packages/antigravity-acp/`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::claude_sign_ins_stay_native_and_others_land_in_the_account_vault`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts.rs::native_evidence_must_match_the_signed_recipe`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/registration.rs::a_fork_keeps_only_a_service_refresh_generation`
- Verified-by: `check:provider-antigravity-check`
- Verified-by: manual:planned for Slice 2 — cross-vendor outbound/inbound Antigravity switch tests and direct/multi-hop Antigravity→Antigravity account rotation refusal tests

### MODIFIED req-9d9b13 @ sha256:202da988637a: Antigravity work remains owner-scoped and bounded by admission

Ordinary session turns include owner prompts, admitted peer/call notices and
owner-scheduled drafts. Supervisor-initiated cross-vendor switching of a single
bound waiting owner-authored prompt under `req-zvd62w` and `AccountSwitchGate`
is admitted as an ordinary owner-prompt handoff, never as unattended automation
or a continuation loop. Do not offer the Provider to unattended automation or
automatic continuation loops (including Supervisor `RequestFollowUp`). Default
Tools targets do not silently select it; explicit owner Tools opt-in for
allowed read-only managed calls still requires the current eligible account and
preset. Match the existing structured review contract and read-only managed
scope; same-model choice follows req-ct2g2g. Do not treat a native or remote
tool as an authorization outside that scope. Suspension/rate-limit/kill-switch
behavior follows req-a8k4mf, req-a8k4mg, req-a8k4mh and never rotates accounts
within the same vendor to continue work. No arbitrary historical artificial cap
or pre-December "only human direct prompt" rule is reintroduced.

The recorded idle-renewal policy (default 60 minutes, configurable) renews on
owner prompts, admitted owner-scheduled drafts and tracked completion notices
after expiry; no unattended renewal requests. Bounded active-wait cache
observation is separately opt-in and needs demonstrated non-polluting delivery,
cadence and net-positive cost evidence. Ordinary turns may admit native-scoped
subagents in the supported proxy lane, one level deep, with lifecycle bounded
by their owning turn and real resource budget; no artificial concurrency cap,
no unmanaged child escaping that scope. These are admission rules, not a
rollout claim.

Source: `components/server-runtime/src/server/agent_tools.rs`,
`components/server-runtime/src/server/managed_calls/selection.rs`,
`components/wire/src/automations/spec.rs`.

- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::antigravity_serves_explicit_fresh_read_only_rounds`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::antigravity_sessions_may_opt_antigravity_into_auto_while_defaulting_off`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::antigravity_reviews_admit_gemini_neon_hydrogen_and_opus_for_any_caller_model`
- Verified-by: `test:components/store/src/account_controls_tests.rs::a_rate_limit_parks_until_it_ends_then_the_next_dispatch_resumes`
- Verified-by: `test:src/core/core_tests.rs::antigravity_drafts_are_scheduled_and_notices_queue_like_any_session`
- Verified-by: `test:components/wire/src/automations/spec.rs::closed_matrix_rejects_antigravity_and_mismatched_combinations`
- Verified-by: `test:components/server-runtime/src/server/session_context/rollover.rs::rollover_allows_owner_prompts_verified_owner_drafts_and_completion_notices_only`
- Verified-by: `test:components/provider-runtime/packages/antigravity-acp/subagents.test.mjs::the facade offers unified 5 subagent tools to ordinary sessions only`
- Verified-by: manual:planned for Slice 2/4 — Antigravity refuses Supervisor `RequestFollowUp` and `supervisor.behaviour_eval` while admitting bound cross-vendor owner-prompt switches

## Verification

1. **Pack, exhaustive strategy & strict L3 codec (`bun test contracts/actor-sdk-v1/session-supervisor-pack/`):**
   Cartesian property test over exhaustive decision table, weekly-scarcity veto,
   `rust_floor` preservation, facts-only anonymization, fake L3 responses
   (wrong slot, duplicate slot, unknown/out-of-set candidate, omitted slot,
   bad/empty JSON, 402/503/timeout), Pack N+1 → N rollback.
2. **Offline replay (`bun tools/replay-supervisor-strategy.ts`):** Workshop Store
   read-only quota/hold windows + ≥ 50 pre-labelled scenarios (incl. boundary
   cases) comparing default vs alternative threshold profiles (zero paid calls).
3. **Rust Core, AccountSwitchGate, Claude `C1`–`C10` & crash suites (Slices 2–3):**
   Canonical `outageId`, source-hold expiry cancellation, global anti-rotation,
   `machine_advanced` settlement, bounded L3 recovery wake, and fake-only
   `claude_c1`..`claude_c10`.

- Verified-by: check:docs-index-check
- Verified-by: manual:specification verified with `vasco spec check --base=origin/main --strict`, `vasco spec check-diff origin/main..HEAD` and `just docs-index-check`

## Open Product Questions for the Owner

*(Settled: name **Supervisor**, off by default, delegation on `session_id`,
Studio `claude-code` allowed with strict protection, **every vendor incl.
Antigravity** eligible for cross-vendor switching with zero intra-vendor
rotation, exhaustive reset/headroom/scarcity/capability strategy, configurable
Top Supervisor defaulting to DeepSeek API, and single-slot Slice 2.)*

1. **Claude admission threshold & pacing defaults (`C3`, `C5`):** Accept the
   `[ASSUMPTION]` defaults of **`≤ 75%` 5h / `≤ 80%` 7d**, **≤ 1 auto-inbound
   per fresh 5-min observation**, **≥ 60 s spacing**, **≤ 6/h**, **60 s quiet
   window**? *Recommendation:* Accept; prevents bursts at the trade-off of
   ~20–30 m for a 4–6 session failover.
2. **Paid API work targets & `matrix-pi-anthropic`:** Keep paid API-key Agents
   strict owner-listed opt-in with a warning chip, and keep
   `matrix-pi-anthropic` outside Slice 3a? *Recommendation:* Yes; avoids
   surprise API spend and isolates Studio native protection.
3. **Secondary Top Supervisor API & Slice 5 study:** Start L3 with DeepSeek
   primary + deterministic bounded-wake fallback only (no second API key yet),
   and approve the separate Slice 5 118+118 behaviour study only after Slice 4?
   *Recommendation:* Yes; adding a secondary API key later needs zero protocol
   changes.
