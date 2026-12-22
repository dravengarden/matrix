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
- **One Rust admission gate & shared-cause coalescer:** Fair waiting, spacing,
  headroom checks, whole-account holds, global anti-rotation, shared-cause
  batching and atomic switch reservations live in the Rust Account/Quota domain
  (`AccountSwitchGate` in `provider_accounts/controls` + `native_admission.rs`).
  The Pack asks and proposes; Rust enforces every limit.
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
- **All vendors including Antigravity; shortest safe path:** Whether, when and
  where to switch is the Supervisor's decision across **every admitted vendor
  including Antigravity** (amending `req-zvd62w` and `req-9d9b13`; same-vendor
  account rotation remains permanently forbidden for every vendor). Automatic
  switching starts with **owner-interactive sessions** on all admitted
  non-Anthropic vendors (`codex`, admitted `named_only` `antigravity`,
  owner-listed `deepseek-harness` / `matrix-pi-deepseek` / `matrix-pi-openai` /
  `matrix-pi-gemini`; Slice 2: ledger-native S2 + Stage 7), then
  **same-runtime-Machine OVH `claude-code`** (Slice 3a:
  `matrix/claude-account-hold` + Stage 4 + Stage 8 + `C1`–`C10`). Cross-Machine
  moves between Hawk/Falcon and OVH are a **separate later slice (Slice 3b)**
  with a dedicated dual-journal protocol. Delegated-child switching requires a
  separate contract update (`chg-dn35k8`, `chg-y04py9` Invariant 3), while
  Slice 1 already covers delegated quota waits via parent `peer_watch`.
- **Configurable Top Supervisor (default DeepSeek API):** Clear switching cases
  are decided deterministically in Rust + Pack with zero LLM tokens. Genuine
  trade-offs and multi-session contention escalate upward (session policy →
  eligible parent → configurable Top Supervisor, defaulting to the plain-API
  **DeepSeek API** `deepseek-flash` with an optional secondary plain API
  provider) using anonymized facts-only JSON and a closed candidate-ID schema,
  falling back deterministically to `wait` + `EscalateOnce` on any error.
  Separate Slice 5 `supervisor.behaviour_eval` ("stopped too early") stays off
  until passing its blind offline benchmark.

Background evidence, live Hawk counts, threshold derivations, external
citations and cost math live in [appendix.md](appendix.md).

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
   No Pack, MCP caller, parent or Top Supervisor may approve permissions/
   elicitations/`docs.present`, sign in or refresh OAuth, spend unlisted money,
   pick unlisted or gated tiers (`Fable`, `Opus Max`, `Astra > high`), push/
   merge/deploy/publish, widen tools/MCP/sandbox/`owns`/floors, mutate its own
   policy/budget/gates, replay uncertain effects, bypass `Blocked`/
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
3. **Zero-quota & degraded-Pack / degraded-Top resilience:** All deterministic
   switching, holds, parking, wakes and `EscalateOnce` notifications consume
   zero LLM tokens and run identically when every model is out of quota or when
   the Top Supervisor API is unreachable, empty-balance or returning bad JSON.
4. **No loops, no flapping, full owner control:** Rust caps switches per
   session (max 3/30 m, 5/2 h) and per root work (max 1 automatic fix per
   cause, max 2/10 m, max 3 cumulative without fresh mandate), plus minimum stay
   (≥ 15 m or ≥ 2 turns) and pair cooldown (≥ 30 m + fresh post-reset reading).
   Every decision writes an immutable receipt and switch marker (`agent_switched`);
   owner can Cancel (while `planned`), Switch Back, Pin or disable globally
   (`sessions.supervisor_enabled`), per folder (`DefaultKey::SupervisorProfileId`)
   or per session.
5. **Global anti-rotation & safety-refusal boundaries:** Rust root-work records
   persist `visited_accounts_by_custody_family` (keyed by account custody
   provider family: `anthropic`, `antigravity`, `openai`, `deepseek`, etc.,
   never conflating hosted model name with account custody) across hops and
   restarts, permanently forbidding direct or multi-hop same-vendor account
   rotation (`A → B` or `A → X → B` on the same custody family to bypass a
   limit; returning to the *exact same* account `A` after reset is Switch Back,
   not rotation). Cross-vendor switching off or onto admitted `named_only`
   Antigravity is allowed under amended `req-zvd62w` and `req-9d9b13`;
   Antigravity unattended automations and Supervisor continuation loops
   (`RequestFollowUp`) stay forbidden. Provider safety flags and refusals
   (`docs/claude-refusals.md`) are permanently never retried or moved.
6. **No new legacy Hub state:** All Supervisor state lives in `home.sqlite3`
   actors (`supervisor:<session_id>`). Zero new fields in `HubInner` and zero
   new legacy main-Store tables.

## Switching Strategy, Escalation Hierarchy & Top Supervisor

### 1. Three Decision Layers, 2-Level Escalation & Shared-Cause Group Plans

| Layer | Owner & Budget | What It Decides & Fail-Closed Behaviour |
| --- | --- | --- |
| **L0: Rust Hard Gates** | Rust (`AccountSwitchGate`, `session:<id>`) · **≤ 50 ms** · non-overridable | Filters candidates **before** any Supervisor layer sees them and re-checks on reservation, commit and handoff: `NeverGrantableCeiling`, `switch_agents` + `agent_initiated_use`, bound owner queue item (`C2`), `AccountState::Ok`, unheld target quota group, global anti-rotation, `refused_work_ids`, same-Machine placement (pre-Slice 3b), Claude `C1`–`C10`, Antigravity `req-zvd62w` admitted `named_only`, anti-flap & budget caps. |
| **L1: Session Policy** | `supervisor:<session_id>` Pack · **≤ 500 ms** · 0 LLM tokens | Runs the ordered 4-step policy below. Resolves every unambiguous case locally without model calls. Crashed/missing Pack fails closed to `RequestPause(wait)` + `EscalateOnce`. |
| **L2: Parent Escalation** | Delegated children only · **0 ms skip** for owner-interactive sessions | **L2a (≤ 2 s, 0 tokens):** ledger message `ChildBlocked` to attached `supervisor:<parent>` Pack for declared priority/difficulty overrides (safe even when parent is Claude, Antigravity or dormant). **L2b (≤ 15 s, opt-in, 1 bounded question, 0 polling):** ONLY if parent is alive, idle (not mid-turn), warm (`idle ≤ 5 m`, matching `IDLE_PARENT_ALERT_AFTER`), non-Claude (`C9`), non-Antigravity (`req-9d9b13`), has quota and is unaffected by the same cause; else instant 0 ms skip to L3. *(Pre-amendment delegated children emit visibility/`Suggest`/`EscalateOnce` only.)* |
| **L3: Top Supervisor** | Configurable plain API via Rust K2 (`supervisor.strategy_eval`) · **≤ 10 s** primary / **≤ 15 s** with optional secondary · 1 attempt, 0 retries | Default: **DeepSeek API** (`deepseek-flash`, `thinking: disabled`, `json_object`, Service vault `deepseek-api-key-v1` via `src/supply/custody.rs`; optional secondary plain API tried once only on primary transport/402/429/5xx/timeout). Called **only** for grey-zone wait-vs-scarce trade-offs, close candidate ties or multi-session group contention. Any error, timeout, budget exhaustion or invalid/out-of-set JSON deterministically falls back to **`RequestPause(wait)` + `EscalateOnce`**. Healthy sessions never depend on L3. |

**Shared-cause coalescing (no stampede, 1 escalation per outage):** Because
per-session actors cannot see sibling sessions, Rust `AccountSwitchGate` owns a
bounded **3 s coalescing window** keyed by `(owner, causeId, causeEpoch)`. When
one exhausted account affects N opted-in sessions (e.g. 12 sessions), Rust
gathers all affected waiting slots and resolves the whole batch together: clear
cases settle deterministically in FIFO order (0 LLM calls); contended or
ambiguous batches trigger **exactly ONE** L3 `supervisor.strategy_eval` call
with the anonymized batch vector (`slots[]` × `candidates[]`) and distribute
approved assignments through `AccountSwitchGate` reservations. Late arrivals on
the same `(owner, causeId, causeEpoch)` attach to the existing group plan or
FIFO queue without re-escalating. Even if a group plan assigns multiple slots
to OVH Claude, `C3`/`C5` still admit at most **1** per fresh 5-min collector
observation (≥ 60 s spacing, ≤ 6/h).

### 2. Ordered 4-Step Decision Policy (Thresholds Grounded in `history-facts.md`)

Evaluated strictly in order **1 → 4** (not a flat weighted sum):

| Step | Rule & Concrete Thresholds | Empirical Grounding |
| --- | --- | --- |
| **1. Wait vs Switch** | **Interactive, small/cold context** (`< 80k` or cache cold): `reset ≤ 15 m` → **Wait**; `15 m < reset ≤ 60 m` → **Grey zone** (deterministic switch if `expiring_surplus`/`on_pace_short` same-tier exists, else escalate L3); `reset > 60 m` or unknown (`DEFAULT_RATE_LIMIT_MS = 1 h`) → **Switch**.<br>**Warm large context** (`context ≥ 80k` AND `idle + reset ≤ cache_ttl` [60 m Claude/Antigravity, 240 m Codex]): `reset ≤ 45 m` → **Wait**; `45 m < reset ≤ 60 m` (120 m Codex) → **Grey zone**; above → **Switch**.<br>**Background / non-urgent:** `reset ≤ 60 m` → **Wait**; above → **Switch**. | `history-facts.md`: human permission wait p90 = **20 m** (median 104 s), short follow-up median = **10 m**; `docs/context-rollover.md` & `cache-and-telemetry.json`: **80k** cutoff where cold resume jumps to 333k–420k vs 40k–81k warm, with **60 m** TTL (Claude/Antigravity) and **240 m** (Codex). |
| **2. Filter Gates, Fit & Headroom** | Drop candidates failing L0 gates, required tools/images/`context_window`/same-Machine placement, or `.matrix/risk.toml` / `models/models.json` `avoid` rules. Apply fresh **admission headroom** (not a guaranteed reserve; unknown/stale fails closed, 0 extra polls): **Claude OVH:** ≤ 10 m fresh, `remaining ≥ 25%` 5h & `≥ 20%` 7d, 1 switch/observation (`C5`); **Codex/Antigravity:** ≤ 15 m fresh (`MAX_CACHED_USAGE_AGE_MS`), `remaining ≥ 20%` (`easy`/`routine`) or **`≥ 30%`** (`hard`); **Paid API:** owner-listed + Rust session/daily USD cap remaining. | `docs/review-routing.md` (`quota_ample` `min_remaining_percent: 20`); `models/routing.json` (`opus:high` median 2.4M tokens vs `analysis` 59k); `snapshot.rs:17` (15 m freshness). |
| **3. Scarcity × Capability Match** | **Tiers** (`models/routing.json`, `models/targets.toml`): **`T1` (`easy`)** (`gemini-helium:high`, `sonnet:medium`, `astra-6-3-low`, `deepseek-v4.1-flash`), **`T2` (`routine`)** (`astra-6-3-medium`, `opus:default`, `gemini-4-neon:high`, `sonnet:xhigh`), **`T3` (`hard`)** (`astra-6-3-high`, `opus:high`, `gemini-4-neon:xhigh`), **`T4` (gated — NEVER auto-selected:** `fable-*`, `opus:max`, `astra > high`).<br>**Scarcity** (using `time_left_pct = (reset - now)/window`): (1) **`expiring_surplus`** (`remaining > time_left + 15%` & `reset ≤ 24 h`, or 5h with `≥ 40%` left & `reset ≤ 2 h`), (2) **`on_pace_short`** (`remaining ≥ time_left`, weekly comfortable), (3) **`scarce_weekly`** (weekly `> 2 d` left & behind pace or `< 40%`), (4) **`paid_api`**.<br>**Match:** `hard (T3)` takes only `T3` — if only `T1`/`T2` left, **never silently degrade**: `RequestPause` + `Suggest(weaker)` + `EscalateOnce`. `routine (T2)` prefers least-scarce `T2`, else `expiring_surplus` `T3`, else escalate L3 / wait. `easy (T1)` prefers `T1`, then surplus/on-pace `T2`; if only `T3` left, allow **only** if `T3` is `expiring_surplus`, else **do not burn scarce strong model** (wait ≤ 4 h or `Suggest` + `EscalateOnce`). | `docs/review-routing.md:152` (linear pace `remaining >= remaining_time_percent`); `chg-tn61bc` risk ceilings & `NeverGrantableCeiling`. |
| **4. Hysteresis & Once-Only Return** | **`min_stay`:** ≥ **15 m** OR **≥ 2 completed turns** before any optional switch (hard failure overrides `min_stay`, subject to flap caps 3/30 m, 5/2 h; root work 2/10 m, 3 cumulative). **`pair_cooldown`:** ≥ **30 m** + fresh post-reset reading (`observed_at_ms > reset_at_ms`) before returning `B → A`. **Switch-back:** evaluated **at most once** per `(causeId, causeEpoch)` at a **dormant turn boundary**; default **`manual`** (1-click chip); opt-in `auto_when_better` returns once only when `min_stay` passed AND destination is cold or paid-API/lower-preference AND original passes fresh admission. | `history-facts.md` (10 m median inter-turn gap); `docs/context-rollover.md` (avoid double cold-cache write). |

### 3. Task Difficulty, Facts-Only Top Supervisor Privacy & Loyalty

- **Task difficulty (Rust-derived, zero prose parsing):** `base = max(preset_effort_tier, declared_risk_tier, risk_toml_path_tier)`, refined by task kind and struggle guard (`≥ 2` verification failures or `> 15` turns prevents lowering below current tier). Unknown/unmapped custom preset defaults to **`same_tier`** (unmapped fails closed to `Suggest`/`EscalateOnce`). L2 (Parent) may adjust difficulty upward or downward with a `reason_code`; **L3 (facts-only Top Supervisor) may NEVER downgrade below Rust's floor** (it has no prompt/code evidence; it only breaks ties inside offered candidates or returns `ask_owner`).
- **Anonymized facts-only L3 wire & loyalty = accountability:** Before calling
  `supervisor.strategy_eval`, Rust replaces every `session_id`, `account_id`,
  `agent_id` and path with ephemeral per-call tokens (`slot_1`, `cand_1`) plus
  structured quota/reset/scarcity/tier/difficulty/switch-count/risk-class/trait
  facts (≤ 4 KiB; **zero** prompts, code, transcripts, real account names or
  credentials unless the owner later opts into a separate redacted task
  summary). L3 has zero write tools, cannot alter policy/budget/gates, and must
  emit closed JSON (`{ decision, assignments[], reason_code, confidence,
  short_rationale }`) referencing ONLY offered `cand_k` IDs (daily Rust cap
  **$0.02/day**, per-session **2 calls/day**). Every decision (L1/L2/L3/fallback)
  records an immutable receipt in the transcript marker/notice card; owner can
  **Cancel** while `planned` or **Switch Back & Pin** at a turn boundary after
  dispatch.

### 4. Staged Rollout & Measured Promotion Gates (`R0` → `R3`)

Because `history-facts.md` records only 7 Antigravity `rate_limited` and 12
all-time `resource_exhaustion` rows (Claude/Codex `QuotaHold` went live
2026-12-22), **R0** combines all historical Hawk quota/hold windows with **≥ 50
deterministic & adversarial scenario vectors**:

| Gate | Scope | Measured Exit Condition |
| --- | --- | --- |
| **R0 → R1** | Offline replay of L1 + L3 (DeepSeek API, facts-only, **≤ $0.02** total) on Hawk history + ≥ 50 vectors | **0** gate/invariant/rotation/downgrade/Claude violations; **100%** valid schema or clean deterministic fallback; L1 settles **≥ 80%** clear cases with 0 LLM calls; L3 **≥ 95%** agreement on ambiguous/group cases with **0** catastrophic choices; p95 ≤ 10 s. |
| **R1 → R2** | Live `Suggest` only on opted-in sessions (≥ 7 d or ≥ 20 confirmed quota events) | **0** Pack throws; **0** false-positive suggestions on unheld/active turns; owner accepts/agrees on **≥ 85%** of suggestions (override/dismissal ≤ 15%); unknown-quota share bounded. |
| **R2 → R3** | Low-risk auto-switch (Slice 2: owner-interactive `easy`/`routine` on non-Anthropic incl. Antigravity; ≥ 14 d or ≥ 25 switches) | **0** lost/duplicated prompts or drained notices; **0** intra-vendor rotations; median quota standstill **< 15 s**; 2-min Switch-Back Undo **< 5%**; L3 spend **≤ $0.02/day**. |
| **R3** | **R3a:** `hard` (`T3`) & multi-session group plans (non-Anthropic). **R3b:** same-Machine OVH `claude-code` (Slice 3a) | R3a requires R2 green. R3b additionally requires **`matrix/claude-account-hold`**, **Hub Sunset Stages 4 & 8**, and **100%** pass on fake-only `claude_c1`..`claude_c10`. |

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
| **C3** | `AccountSwitchGate` (`provider_accounts/controls` + `native_admission.rs`) | **One shared per-account Rust gate, unchanged concurrency, 1-at-a-time spaced inbound & fair FIFO queue (zero waves):** Covers both default and named bindings of the same Claude account (`controls.rs:governed`). Existing concurrency/resource limits never increase (never defaulting to unbounded `Concurrent`). Multi-session failovers (including L3 group plans), resets, restarts and hold releases wait in **one fair FIFO queue**, admit **1 at a time**, spaced **≥ 60 s**, capped at **≤ 6/rolling 60 m** and **≤ 20/24 h**, after a **≥ 60 s quiet window** on restart/reset/hold-release (`[ASSUMPTION]`). | `claude_c3_shared_gate_fifo_pacing_and_no_waves`: 12 fake Codex sessions fail simultaneously + simulate reset, Controller restart and hold release → strict FIFO order, concurrency ≤ baseline cap, 0 switches in 60 s quiet window, ≥ 60 s spacing, 7th switch in 1 h waits cleanly. |
| **C4** | `provider_account_controls`, `matrix/claude-account-hold`, `AccountSwitchGate` | **Clear account rejection holds the account; weak signals only pause new auto-switches into it:** Clear login/auth rejection, verification/location, suspension or policy notice locks the **entire account** in `provider_account_controls` (`stops_units` where applicable, person-only release). Weak signals (429 without clear cause/reset, usage mismatch, or 2 independent safety refusals) **only pause new automatic switches into that account** and inform the owner — they **never** call `stops_units` and **never** block owner-sent prompts (person clears auto-pause). Ordinary matched `RateLimited(resetsAt)` simply skips Claude. | `claude_c4_clear_hold_vs_weak_auto_pause_and_ordinary_quota`: clear auth/verification/suspension holds whole account + blocks units until person release; unexplained 429 or 2 independent refusals pause only new auto-inbound switches while running units and manual owner prompts continue; ordinary `RateLimited(resetsAt)` skips cleanly. |
| **C5** | `AccountSwitchGate`, cached `claude-code` usage collector | **Admission threshold & at most 1 auto-switch per fresh usage observation (zero extra polls):** Automatic inbound switch requires a cached collector snapshot present, `!stale`, unexpired across reset boundaries, **≤ 10 min old** (matching `observed_at_ms` & account generation), with applicable windows meeting **`five_hour ≤ 75%`** and **`seven_day` / scoped `≤ 80%`** admission thresholds (`[ASSUMPTION]`; distinguish verified `not_applicable` e.g. Ultra without `five_hour` from `unknown`, which fails closed). **At most ONE automatic inbound switch per fresh successful usage observation** — the next waits for the regular 5-min collector update (**0** extra polls). | `claude_c5_admission_threshold_one_per_observation_zero_extra_polls`: test 76% 5h, 81% 7d, 11 m / post-reset snapshot, `stale: true`, unknown window → skipped with **0** extra collector calls; fresh 74%/79% admits 1st switch, holds 2nd until next observation; verified `not_applicable` 5h with fresh 7d ≤ 80% admitted. |
| **C6** | `session:<id>`, `AccountSwitchGate` | **Zero Claude-to-Claude rotation across multi-hop switches (Anthropic specialization of global anti-rotation):** Rust root-work record persists `visited_accounts_by_custody_family` across restarts/cases, permanently refusing direct (`Claude A → Claude B`) and multi-hop (`Claude A → Codex → Claude B`) rotation onto another Anthropic account. | `claude_c6_forbids_direct_and_multihop_claude_rotation`: `Claude A → Claude B` and `Claude A → Codex → Claude B` (same root work, across restart) both return `refused(vendor_account_rotation_forbidden)`, 0 frames to `Claude B`. |
| **C7** | `session:<id>`, `session_context_digest.rs`, `AccountSwitchGate` | **Dormant outbound switch-away sends 0 bytes to Claude:** Moving waiting work away from an ordinarily exhausted Claude session requires confirmed dormancy (running turn or trailing `Busy -> Running` untouched), non-Anthropic account custody target (`custody_family != "anthropic"`, including Codex or admitted Antigravity under amended `req-zvd62w`), zero refusal hold (`C8`), and a local Rust digest with zero closing/summary/compaction RPC to Claude. | `claude_c7_outbound_switch_away_zero_claude_traffic`: 1 running + 1 dormant fake Claude session on exhausted account → running untouched until `EndTurn`; dormant moves to fake Codex/Antigravity via local digest with **0 bytes / 0 RPCs** on fake Anthropic transport. |
| **C8** | `session:<id>`, `session_context_digest.rs`, `AccountSwitchGate` | **Safety refusals never retry, never move and never leak into handover digests:** On `StopReason::Refusal` or provider safety flag, record refused work IDs permanently on the Rust root-work record, keep session hold across trailing `Busy -> Running`/idle/reconnect, forbid retrying or moving that work across Providers, **exclude refused requests and partial outputs from `session_context_digest.rs`**, and on 2 independent refusals pause only new auto-inbound switches (`C4`, never stopping running units). | `claude_c8_safety_refusal_never_retries_moves_or_leaks_digest`: inject `StopReason::Refusal` + trailing `Busy -> Running` + new explicit turn + switch to fake Codex → refused work cannot auto-move, `session_context_digest.rs` omits refused request/partial reply, 2nd refusal pauses auto-inbound only. |
| **C9** | `session:<id>`, `scheduler.rs`, `AccountSwitchGate` | **Supervisor-written prompts, retries and behaviour-adviser calls stay OFF on Claude:** Reject every Supervisor-originated `RequestFollowUp`, `RequestRollover`, worker restart and `supervisor.behaviour_eval` targeting a Claude session; audit active ACP v2 paths so Supervisor never stacks on hidden retries. *(Facts-only L3 `supervisor.strategy_eval` calls DeepSeek API with 0 bytes to Anthropic and 0 prompts to any session, so it may arbitrate switches involving Claude strictly under L0 `C1`–`C10`.)* | `claude_c9_forbids_supervisor_generated_prompts_and_retries`: hostile Pack emits `RequestFollowUp`, `RequestRollover`, restart and `supervisor.behaviour_eval` on fake Claude → all refused, 0 frames; `supervisor.strategy_eval` sends 0 bytes to fake Anthropic. |
| **C10** | `session:<id>`, `src/config.rs`, `AccountSwitchGate` | **Migration gate, irreversible advance settlement, kill switch & fail-closed Pack boundary:** Automatic Claude switching stays off behind `sessions.supervisor_claude_switch_enabled = false` until Stage 4 (`matrix/claude-safety`) passes. Revoking grant/kill-switch/Pin during `planned` cancels cleanly; once `machine_advanced`, Rust settles identity/journal forward while keeping target stopped/undispached with queue intact. Crashed Pack or malformed JSON fails closed to manual Claude. | `claude_c10_migration_gate_advance_settlement_and_fail_closed`: flag off blocks auto switches; revoke/Off/Pin at `planned` cancels; revoke/Off/Pin after `machine_advanced` settles journal with target stopped & queue intact; crashed fake `workerd` + garbage JSON → 0 mutations, 0 frames. |

## Actor Message, Command & Consistency Contract

No new Actor ABI primitives; reuses `Actor`, `Log`, `Message`, `Wake`, `Effect`
and `Object` (`chg-zvd8v2`), and `observability/signal-codes.toml` (`req-fs2rgm`)
for registered signal codes.

| Payload / Effect | Direction | Key Fields & Semantics |
| --- | --- | --- |
| `supervisor.attach` / `supervisor.config` | Owner ingress → `supervisor:<id>` | Explicit `component_turn("session-supervisor", ...)` init (`enabled`, `ownerGen`, `snapshot`; Slice 2+ adds `profileId`, `profileRev`, `policyRef`). Off sessions create zero rows |
| `SupervisionSnapshot` | Hub observer (pre-Stage 7) or `session:<id>` → `supervisor:<id>` | Authoritative finite projection: `sessionRef { homeId, homeEpoch, sessionId, incarnation, ownerGen, clearGen, agentNo }`, `revisions { sessionRev, queueRev, accountControlRev, grantRev }`, `queueHead? { queueItemId, cmid, contentDigest, origin, trigger }`, `difficultyFact`, `workSummary`, `watchedChildren`, `blockers`, `usableAgents` |
| `FactsChanged` | `session:<id>` / Hub observer → `supervisor:<id>` | `source`, `sourceRev`, `causeId`, `signalCode`, `certainty`, `deliveryState`, `evidenceRefs` (wraps registered `observability/signal-codes.toml` code; never parses shown prose, prompts, files or secrets) |
| `ChildBlocked` / `ParentGuidance` | `supervisor:<child>` ↔ `supervisor:<parent>` | Zero-LLM L2a ledger message (`rootWorkId`, `causeId`, `difficultyFact`, `deadlineMs` → optional priority/difficulty override with `reasonCode`) |
| `matrix.wake` | Ledger `Wake` → `supervisor:<id>` | `caseId`, `caseGen`, `dueAt` (internal policy timer / once-only post-reset check; never implicit `ScheduleWakeup`) |
| `InterventionRequested` | `supervisor:<id>` → `session:<id>` (post-Stage 7/8) or Rust producer (Slice 1) | `actionId`, `caseId`, `expectedFacts` (`incarnation`, `ownerGen`, `clearGen`, `agentNo`, `sessionRev`, `queueRev`, `queueItemId?`, `contentDigest?`, `cmid?`, `accountControlRev`, `grantRev`, `workStepId`), `grantRef`, `action`, `decisionReceipt` |
| `InterventionDisposition` / `InterventionOutcome` | `session:<id>` → `supervisor:<id>` | `actionId`, `status` (`accepted` \| `refused` \| `stale`) / `outcome` (`applied` \| `not_applied` \| `partial` \| `unknown`), `reasonCode`, `receiptRef`, `currentFacts` |
| `WorkReported` | Child work owner → `session:<parent>` | `rootWorkId`, `workId`, `attempt`, `outcome`, `evidenceRef`, `noticeId` (always lands on `session:<parent>`, which projects to `supervisor:<parent>` if attached) |
| `supervisor.strategy_eval` | `AccountSwitchGate` / `supervisor:<id>` → Rust K2 (`matrix.effect`) | Configurable Top Supervisor (default DeepSeek API `deepseek-flash` + optional secondary plain API; 10 s primary / 15 s combined, 1 attempt, 0 retries, $0.02/day cap). Anonymized ephemeral-ID structured facts only (single slot or shared-cause batch); closed JSON selecting only offered `cand_k` \| `wait` \| `ask_owner` + `reason_code` + `confidence`. Falls back to `wait` + `EscalateOnce` on any fault. |
| `supervisor.behaviour_eval` | `supervisor:<id>` → Rust K2 (`matrix.effect`, Slice 5 only) | Optional Class 3 `Unverifiable` (`sends_prompt() == true`, 30 s spaced, 10 s, 1 attempt, non-Claude/non-Antigravity only). Structured facts default; closed `JudgeOutputV1` (`done` \| `waiting` \| `possibly_unfinished` \| `unknown`). Off by default until 118+118 offline study passes. |

**Closed action set emitted by `supervisor:<session_id>` (6 actions; `Noop`/`Wait` are internal):**

| Action | Allowed Phase | Rust Preconditions & Effect |
| --- | --- | --- |
| `Suggest` | Slice 1+ | Read-only UI card/chip (reason, reset time, eligible candidates, cold-cache note, decision receipt). Zero provider traffic. |
| `EscalateOnce` | Slice 1+ | Dedicated prompt-free Rust notification producer writes one deduplicated owner intent in `notification_intents` keyed by Rust-generated **`(owner, causeId, causeEpoch)`** (`supervisor-quota:<owner>:<causeId>:<causeEpoch>`); `input_still_waits()` directly re-checks owner, opt-in, active hold and waiting work before send; coalesces 12 sessions on 1 account to 1 alert; replay/restart/rebuild never re-notifies. |
| `RequestAdvance` | Slice 2+ (all admitted non-Anthropic incl. Antigravity), Slice 3a+ (same-Machine OVH Claude) | Bound to one owner queue item (`queueItemId`, digest, `cmid`, `queueRev`, `compute_dispatch_origin == Owner`, proven `not_dispatched`), explicit `(agent_id, revision)` passing `switch_agents` AND target `agent_initiated_use`, dormant, zero uncertain effects, approved by L0 Rust resolver + `AccountSwitchGate` (global anti-rotation, headroom, fair FIFO; Claude `C1`–`C10`), retains unclaimed queue & S3 work + ≤ 10 KiB local Turn-0 digest excluding refused content (`C8`), appends `agent_switched` + decision receipt, dispatches ONLY that bound prompt. |
| `RequestFollowUp` | Slice 4+ (non-Claude, non-Antigravity) | Idle `EndTurn`, verified unmet acceptance evidence or goal contract, within Rust root budget, Class 3 prompt spacing (`C9` & `req-9d9b13` forbid on Claude/Antigravity). |
| `RequestRollover` | Slice 4+ (non-Claude) | Dormant, `provider-context-limit` or cold cache, `rollover_on_context` grant (`C9` forbids on Claude). |
| `RequestPause` | Slice 2+ | Always narrowing: pauses auto-drain, parks with `all_exhausted`, `downgrade_blocked` or `human_required` banner and 1 durable `Wake` if reset is known. |

**Consistency, lifecycle & Pack upgrades:**
- **Causal action identity:** `actionId = hash(homeId, incarnation, rootWorkId, causeId, stepId, slot)` with canonical payload digest — **never includes runtime `homeEpoch`** (`ledger.rs:283`; `homeEpoch` fences stale executors/messages only). Separate from K1 `op_id`; consumed `actionId` receipts survive for the work's lifetime.
- **Out-of-order, stale & lifecycle:** Per-source revisions drop older events; gaps request `SupervisionSnapshot`. Mismatched `expectedFacts` return `stale` without burning budgets. **Hub → Actor move (Stage 7/8):** bumps `ownerGen`, invalidating prior intents; open cases re-sync snapshot while Rust receipts/budgets move with `session:<id>`. **Fork:** new identity, zero copied cases/budgets. **Clear:** closes old conversation cases, bumps `clearGen`. **Trash/Restore:** atomic idle-only Trash (`req-6d2x7b`) pauses Supervisor; Restore stays asleep until re-validated. **Delete:** tombstones `supervisor:<id>` with `session:<id>` in the deleted-actor journal (`req-hs7a09`).
- **Pack upgrades & rollback:** Pack persists `(pack_generation, policy_revision, state_schema_version)` with rule-namespaced `cases[ruleId]`. Older Packs preserve unknown keys and freeze unrecognized open cases cleanly (zero throws, avoiding `MAX_ATTEMPTS = 10` parking).

## Prioritized Case Table

Rules evaluate strictly from **P0 → P3**; at most one mutating action per causal
step; unknown `signalCode` defaults to `EscalateOnce` (tell person) with zero
mutation.

| Priority & Case | Signal & Reliability | Decider | Action & Rust Limit | Claude (`C1`–`C10`) & Antigravity |
| --- | --- | --- | --- | --- |
| **P0: Uncertain turn / delivery / notice** | `MayHaveSent`, `AbandonedUnknown`, `session_delivery_hold`, mid-turn drop, trailing `Busy -> Running` (High) | Core → Person | Fence + `RequestPause(human_required)`; 0 auto-retries or switches | Hard stop (`C2`) |
| **P0: Account blocked / suspended / revoked / policy / auth expired** | `AccountState::{Blocked, Suspended, NeedsAttention, VerificationRequired, LocationUnsupported}`, ACP `-32000`, repeated 401/403 (High) | Core → Person (cross-vendor switch allowed off dormant session) | Hold account (`stops_units`), 0 login loops; dormant non-refused session may switch cross-vendor (never same-vendor rotation) | Whole-account person-only hold (`C4`, `matrix/claude-account-hold`); blocks all inbound; never same-vendor rotation (`C6`); dormant 0-byte outbound allowed (`C7`, `req-zvd62w`) |
| **P0: Provider safety refusal / bad input** | Typed `StopReason::Refusal`, safety flag, `400 INVALID_ARGUMENT` (High) | Core → Person | Hold session, record refused work ID on root work, exclude from digest, 0 retries, 0 cross-Provider moves | Hard stop (`C8`); 2 independent Claude refusals pause only new auto-inbound switches (`C4`) |
| **P0: Owner Stop / Pause / Pin / Budget / Deadline** | Owner command, Rust root-work budget or `deadline_at_ms` (High) | Core | Cancel `planned` interventions; if already `machine_advanced`, settle identity/journal forward with target stopped & queue intact (`C10`) | Compliant (`C9`, `C10`) |
| **P0: Permission / elicitation / `docs.present` pending** | Pending request ID / approval ledger (High) | Human (Sup reminds) | Wait; existing 2 m reminder (`MAX_REMINDERS=3`); 0 auto-approvals | Compliant (`C2`, `C9`) |
| **P1: Quota exhausted (ordinary, known reset)** | Existing confirmed `QuotaHolds` & cached usage (Slice 1; missing facts stay `unknown`, zero prose parsing); Slice 2+ adds normalized Codex signals (High) | L0 Rust gates → L1 4-step policy → L2/L3 Top Supervisor on ambiguity or shared-cause batch | Slice 1: `Suggest` + `EscalateOnce` (`(owner, causeId, causeEpoch)`). Slice 2/3a: Step 1–4 policy → `Wait` (`Wake`), `RequestAdvance` on bound owner prompt (3/30 m, 5/2 h, `min_stay` 15 m/2 turns), or `RequestPause` + `EscalateOnce` (no silent hard-task downgrade) | **All vendors incl. Antigravity** (Slice 2, `MODIFIED req-zvd62w`/`req-9d9b13`, 0 bytes outbound, admitted `named_only` inbound, ≥ 20%/30% headroom, 0 intra-vendor rotation). **OVH `claude-code`** (Slice 3a, same-Machine): fair FIFO, 1/observation, ≥ 60 s, ≤ 6/h, `≤ 75%` 5h / `≤ 80%` 7d (`C1`–`C5`, `C10`); 0-byte dormant outbound (`C7`) |
| **P1: Delegated executor waiting on confirmed quota hold (≥ 10 m)** | Opted-in parent's authenticated `peer_watch` (`sender + target + creation prompt + task_id`) blocked ≥ 10 m (High) | L1 / L2a parent observes | Slice 1 (Case 2): show reason in parent work view + `EscalateOnce` to owner; **never** wakes idle/Claude parent, switches child or resends prompt | Compliant (`C1`–`C10`; read-only observation + owner alert) |
| **P1: Quota nearly used up** | Fresh cached usage ≥ 95% (Medium) | L1 fixed rule | Record / `Suggest` only by default; opt-in `conserve_headroom` on non-Claude after `min_stay` | Claude inbound gated at `≤ 75%` 5h / `≤ 80%` 7d (`C5`, 0 extra polls); Antigravity/Codex at `≤ 80%` (`≤ 70%` hard) |
| **P1: Rate limit (429) & overload (529/503)** | Structured 429 / `provider-overloaded` / 5xx (Med–High) | Core + L1/L3 | Ordinary 429 → Step 1–4 policy; 3 overload failures/10 m → 5–30 m circuit + dormant switch on proven `not_dispatched` owner prompt | Ordinary 429 skips Claude; **unexplained 429** pauses only new auto-inbound switches + tells owner (`C4`, never `stops_units` or blocking owner prompts) |
| **P1: Model retired** | `model_retired` / `MODEL_NOT_FOUND` (High) | L0 + L1 | `RequestAdvance` to listed same-tier replacement, else `EscalateOnce` | Inbound to OVH Claude / admitted Antigravity allowed; zero same-vendor rotation (`C6`) |
| **P1: No slot / crash / crash loop / Machine offline / disk-mem pressure / transient disconnect** | `capacity_waiters`, `crashed_drain`, `machine_control`, `HostResources`, L1/L1b (High) | Always-on Core (Sup notifies if deadline at risk) | Core owns drain, replay (≤ 180 s), slot wait & crash circuit; Sup only `EscalateOnce` on deadline breach (never restarts workers) | OVH offline → zero fallback route (`C1`); post-restart 60 s quiet window (`C3`); 0 auto-restarts (`C9`) |
| **P2: Background work / child finished unhandled or child gone** | S3 `peer_notices` / `WorkSummary` (`result_available && !result_consumed`), deleted/trashed child (High) | L1 fixed rule | Slice 4: `Suggest` / `EscalateOnce` (to `session:<parent>` or Owner); 0 duplicate notices | Compliant (`C9`: no Supervisor `RequestFollowUp`) |
| **P2: Context too large / compaction failed** | `provider-context-limit`, `compaction_update.failed` (High) | Core + L1 | Existing `context_rollover.rs` or `RequestRollover` (max 1/15 m, non-Claude) | `Suggest` only on Claude (`C9`) |
| **P3: Missing completion evidence** | Delegated/goal `STATUS: done` missing required test receipt / commit / `EVIDENCE` (High when contract declared) | L1 fixed rule | Slice 4 (first behaviour rule): `Suggest` / `EscalateOnce(parent)`; later max 1 `RequestFollowUp` on non-Claude/non-Antigravity | Local check + `EscalateOnce(parent)` only (`C9`, `req-9d9b13`) |
| **P3: Normal `EndTurn` ("stopped too early" vs waiting vs done) / repetition / compaction drift** | Unstructured normal `EndTurn` (118 Hawk samples, Low reliability today) | Offline study → optional `supervisor.behaviour_eval` (Slice 5) | Stays **offline study** until precision ≥ 95% & 0 false continues on real decision waits; always `record_only` → `Suggest` first; advice only | Permanently off on Claude (`C9`) and Antigravity (`req-9d9b13`) |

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
1. **Shipped (`main` + Slice 1 on `matrix/sess-yhkc8sgk`):** S1 (`session_agents`,
   `agent_switched`), S3 core (`session_work`, durable `peer_notices`/
   `approval_notices`, admission locks), `notification_intents`,
   `observability/signal-codes.toml`, and Slice 1 observation-only Supervisor
   (`session-supervisor` Pack, Cases 1 & 2, `Suggest`, `EscalateOnce`, UI).
2. **Minimum required for Slice 2 (owner-interactive sessions across all
   admitted non-Anthropic vendors INCLUDING Antigravity):**
   - **Contract amendments:** `MODIFIED req-zvd62w` & `MODIFIED req-9d9b13`
     (below) + narrow amendment to `chg-dn35k8` decisions 16 & 19.
   - **Hub Sunset Stages 1–7 + backup verification** (including transitive
     Stages 3, 4, 5 required by Stage 6; does NOT wait for full Stages 9–11):
     ledger-native advance journal, reservation, marker & projection commit in
     Stage 7, plus work-lease/notice interop with still-legacy S3 producers and
     S1 Machine protocol compatibility.
   - **S2 queued-prompt advance** bound to 1 immutable owner queue item (`C2`),
     explicit `(agent_id, revision)` + `agent_initiated_use` check, and
     `session_context_digest.rs` excluding refused turns.
   - **Rust `AccountSwitchGate` + Shared-Cause Coalescer + Difficulty + L3 Top
     Supervisor (`supervisor.strategy_eval`)** + normalized Codex quota signals
     (Antigravity `QuotaHolds` already exists) + **R0 offline replay gate**.
3. **Minimum added for Slice 3a (same-runtime-Machine OVH `claude-code`):**
   - Prerequisite **`matrix/claude-account-hold`** + **Hub Sunset Stages 4 & 8**
     + **Rust `C1`–`C10`** (default+named binding unification, ACP v2 retry
     audit, 1 switch per fresh usage observation, weak-signal auto-pause) +
     **R2 → R3b** gate.
   - **Slice 3b (separate later slice):** Hawk/Falcon ↔ OVH cross-Machine
     advance protocol (dual-end journals, source retirement proof, destination
     admission, independent OVH release if Machine changes are required).

| Slice | Scope & Owned Paths | Entry Conditions | Success Measurement |
| --- | --- | --- | --- |
| **Slice 1 — Observe, `Suggest` & `EscalateOnce` (Cases 1 & 2) [SHIPPED on branch]** | `session-supervisor` Pack (`contracts/actor-sdk-v1/session-supervisor-pack/**`), per-session opt-in (off by default) + global `sessions.supervisor_enabled`, one-way rebuildable Controller observer, Cases 1 & 2, prompt-free Rust notification producer (`(owner, causeId, causeEpoch)` + live `input_still_waits()`), Desktop/Phone UI + Storybook (`components/server-runtime/src/server/session_supervisor/**`, `notifications.rs`, `web/src/supervisor/**`). | None (`b6a9099b2`); zero Hub writes; zero worker/OVH edits | 0 Pack throws; off = 0 actors; 12 sessions on 1 account → 1 alert; 0 replay pushes; `just check-compact` green |
| **Slice 2 — Ordered Strategy, Top Supervisor & Non-Anthropic Auto-Switch (incl. Antigravity)** | Explicit non-Anthropic allowlist (`codex`, admitted `named_only` `antigravity`, owner-listed `deepseek-harness` / `matrix-pi-{deepseek,openai,gemini}`; excludes ALL Anthropic incl. `matrix-pi-anthropic`), folder defaults + Profiles (`sp-…`), Rust `AccountSwitchGate` + 3 s Shared-Cause Coalescer + global `visited_accounts_by_custody_family` & `refused_work_ids`, Rust difficulty derivation, ordered 4-step Pack policy + L2a zero-LLM parent escalation, configurable L3 `supervisor.strategy_eval` (default DeepSeek API via Service vault `deepseek-api-key-v1` + optional secondary plain API, ephemeral-ID facts-only JSON, $0.02/day cap, wait+notify fallback), R0 replay harness, ledger-native S2 bound to 1 owner prompt, digest refusal exclusion, irreversible `machine_advanced` settlement, decision receipts + Cancel / Switch Back & Pin UI. | Slice 1 + **`MODIFIED req-zvd62w`/`req-9d9b13`** + **Hub Sunset Stages 1–7 + backup verification** + ledger-native S2 + S3 interop + S1 Machine compat + **R0** pass | R0→R1→R2 gates pass: 0 gate/rotation/downgrade violations; L1 resolves ≥ 80% clear cases; R2 median standstill **< 15 s**, **0** lost/duplicated prompts, 2-min Switch-Back Undo **< 5%**, L3 spend **≤ $0.02/day** |
| **Slice 3a — Same-Machine OVH `claude-code` auto-switch (`C1`–`C10`)** | Enables `sessions.supervisor_claude_switch_enabled = true` strictly where no runtime Machine change is needed (same-Machine OVH `claude-code` inbound & dormant 0-byte outbound); Rust `C1`–`C10` + fake-only `claude_c1`..`claude_c10`. | Slice 2 (**R2** green) + **`matrix/claude-account-hold`** + **Hub Sunset Stages 4 & 8** + **P2/P3 (`chg-qrmhf1`)** | All 10 fake-only `claude_c1`..`claude_c10` & Stage 4 fake-OVH checks 100% green (**0** extra polls, byte-identical `PassthroughBaseline`, **0** waves, **0** direct/multi-hop Claude rotation, **0** bytes outbound); **0** account warnings |
| **Slice 3b — Cross-Machine Hawk/Falcon ↔ OVH advance protocol** | Dedicated dual-journal cross-Machine advance protocol (source retirement proof, destination journal admission, recovery fault injection, separate OVH Machine release if needed). | Slice 3a + cross-Machine protocol spec & Machine release acceptance | Fault-injected cross-Machine handoffs pass with **0** split-brain journals and byte-identical OVH `PassthroughBaseline` |
| **Slice 4 — Missing completion evidence & unhandled finished work** | Adds trusted acceptance & result-consumption projection in Core + `missing_evidence.ts` and `unhandled_work.ts` Pack rules graduating `record_only` → `Suggest` → `EscalateOnce` (and later bounded non-Claude/non-Antigravity `RequestFollowUp`). | Slice 1/2 + Core acceptance/result-consumption projection | ≥ 90% actionable precision on Suggest; zero false nudges on waiting/done turns |
| **Slice 5 — Behaviour adviser study (`supervisor.behaviour_eval`), delegated-child contract & `superagent` retirement** | Offline 118+118 blind benchmark comparing deterministic baseline vs `deepseek-flash` (facts-only vs redacted tail) vs 1 non-Claude alt (`models/pilots/**`, `evals.sqlite`). Only if precision ≥ 95% and **0** false continues on decision waits: ship opt-in `supervisor.behaviour_eval` (non-Claude/non-Antigravity, $0.02/day shared cap) and retire `server/superagent/`. Separately amend delegation contract if delegated-child switching is wanted. | Slice 4 + offline 118+118 benchmark pass + owner opt-in | Offline: ≥ 95% precision, **0** false decision-wait continues, ≥ +10 pp over baseline, ≥ 98% valid JSON; live cost ≤ $0.02/day; zero unconsented text sent to PRC |

## Delta

### ADDED req-ap5w01: Optional Supervisor Pack actor is strictly separated from Rust session facts and authority

Each opted-in session runs one lazy TypeScript Pack actor
(`supervisor:<session_id>`, component `session-supervisor`, no aliases) sharing
one stateless `workerd` pool, adding zero fields to `HubInner` and zero legacy
main-Store tables. Rust owns all session facts, hard budgets, attempt counters,
global anti-rotation (`visited_accounts_by_custody_family`), `refused_work_ids`,
consumed causal `actionId` receipts, owner grants and `NeverGrantableCeiling`
(blocking gated tiers `Fable`, `Opus Max`, `Astra > high` and policy/budget
self-mutation across every Supervisor layer). A missing, stopped or parked Pack
leaves `session:<id>` behaving unchanged.

- Verified-by: manual:planned for Slice 1/2 — Pack statelessness check, hostile-Pack/hostile-L3 tests proving Rust enforces hard budgets, anti-rotation and `NeverGrantableCeiling`, and degraded-Pack tests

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

### ADDED req-ap5w03: Single Rust AccountSwitchGate owns fair waiting, spacing, shared-cause coalescing and reservations

Fair queuing, spacing, headroom checks, concurrency limits, shared-cause
batching (3 s coalescing window producing at most ONE escalation and ONE group
plan per `(owner, causeId, causeEpoch)`) and atomic switch reservations belong
to the Rust Account/Quota domain (`AccountSwitchGate` in
`provider_accounts/controls` + `native_admission.rs`), never a second
TypeScript capacity scheduler. Shared-cause account outages coalesce to one
owner notification and serialize waiting sessions without waves or retry
amplification across the delegation tree (depth ≤ 2 edges, Rust root-work
budget).

- Verified-by: manual:planned for Slice 2/3 — 12- and 16-session concurrent exhaustion single-escalation & group-plan tests, depth-2 anti-amplification tests and shared-cause alert coalescing tests

### ADDED req-ap5w04: OVH claude-code is admitted as an automatic switch target strictly under Rust invariants C1–C10

Consuming prerequisite `matrix/claude-account-hold` and gated behind Hub Sunset
Stage 4 (`matrix/claude-safety`) and `sessions.supervisor_claude_switch_enabled`,
Rust enforces `C1`–`C10` independently of any Pack, parent or Top Supervisor:
same-Machine OVH `claude-code` path only with byte-identical
`PassthroughBaseline` and zero fallback route (`C1`; cross-Machine
Hawk/Falcon↔OVH is separate Slice 3b); exact-once delivery of one bound owner
queue item only when proven unsent (`C2`); shared per-account `AccountSwitchGate`
unifying default and named bindings, unchanged concurrency, fair FIFO queue
(including for L3 group plans), 1-at-a-time ≥ 60 s spacing, ≤ 6/h, ≥ 60 s
post-reset/restart/release quiet window (`C3`); clear auth/verification/
suspension/policy holds whole account while weak signals (unexplained 429, 2
refusals) pause only new auto-inbound switches without stopping units or
blocking owner prompts (`C4`); cached collector admission thresholds (`≤ 75%`
5h, `≤ 80%` 7d, `!stale`, unexpired, ≤ 10 m) with **at most 1 auto-switch per
fresh observation** and 0 extra polls (`C5`); zero direct or multi-hop
Claude→Claude rotation tracked on Rust root work (`C6`); dormant 0-byte
outbound switch-away to any eligible non-Anthropic vendor via local Rust digest
(`C7`); safety refusals never retried, moved or leaked into handover digests
(`C8`); Supervisor-written prompts, retries and `supervisor.behaviour_eval` OFF
on Claude while facts-only L3 `supervisor.strategy_eval` sends 0 bytes to
Anthropic (`C9`); and migration gate / irreversible `machine_advanced`
settlement / fail-closed Pack boundary (`C10`).

- Verified-by: manual:planned for Slice 3a — fake-only Rust test suite `claude_c1`..`claude_c10` (zero live Anthropic traffic) and Stage 4 fake-OVH `PassthroughBaseline` check

### ADDED req-ap5w05: Automatic provider switching follows an ordered 4-step policy across all admitted vendors with zero intra-vendor rotation

`RequestAdvance` runs as its own owner-granted automatic operation (requiring
explicit `(agent_id, revision)` and target `agent_initiated_use`, amending
`chg-dn35k8` #16/#19) on dormant owner-interactive sessions across all admitted
non-Anthropic vendors including Antigravity in Slice 2 (under amended
`req-zvd62w`/`req-9d9b13`; OVH Claude enters in Slice 3a; delegated children
stay non-switchable until separately amended). Rust + Pack evaluate the ordered
4-step strategy (wait-vs-switch thresholds derived from cache TTL & latency,
L0/capability/headroom filter, scarcity × Rust-derived task difficulty matching
that never silently downgrades `hard` work and never burns scarce `T3` weekly
quota on `easy` work, and hysteresis with `min_stay` ≥ 15 m / 2 turns, 30 m
pair cooldown, flap caps 3/30 m & 5/2 h, and once-only turn-boundary return
evaluation defaulting to `manual`). Global anti-rotation forbids direct or
multi-hop same-vendor account switching across every vendor. Each switch binds
one immutable owner queue item, retains unclaimed queue/S3 work/approvals/
drafts, attaches a ≤ 10 KiB local digest excluding refused turns, writes an
S1-compatible `agent_switched` marker with immutable decision receipt, and
always preserves owner Cancel (`planned`), Switch Back and Pin.

- Verified-by: manual:planned for Slice 2 — ordered 4-step policy & threshold tests, easy+strong-only & hard+weak-only tests, queue-head edit/reorder refusal tests, `agent_initiated_use` tests, global multi-hop anti-rotation tests, `machine_advanced` revoke-settlement tests and anti-flap fuzzing

### ADDED req-ap5w06: Signals reuse signal-codes.toml, rules prioritize P0–P3, and unknown codes default to telling the person

All Supervisor inputs wrap registered `observability/signal-codes.toml` codes
(`req-fs2rgm`), evaluate strictly in P0→P3 priority order, preserve unknown
Pack keys cleanly across Blue/Green upgrades and LKG rollbacks, default
unrecognized codes to `EscalateOnce` with zero mutation, and start behaviour
rules with objective missing completion evidence while keeping "stopped too
early" in offline study.

- Verified-by: manual:planned for Slice 1/4 — signal-registry projection tests, unknown-code escalation tests, Pack N+1→N rollback tests and `missing_evidence` fixture tests

### ADDED req-ap5w07: Configurable Top Supervisor (default DeepSeek API) is facts-only, bounded, accountable and rollout-gated

L3 switching arbitration (`supervisor.strategy_eval`) uses a configurable plain
API provider defaulting to DeepSeek API (`deepseek-flash`, `thinking: disabled`,
`json_object`, explicit owner-bound Service vault `deepseek-api-key-v1` via
`src/supply/custody.rs`, never Machine credential files) with an optional
secondary plain API fallback, 10 s primary / 15 s combined timeout, 1 attempt,
0 retries, and Rust caps ($0.02/day host, 2 calls/day/session). Rust sends only
anonymized ephemeral-ID structured facts (zero prompts, code, transcripts, real
account names or credentials), enforces L0 pre-filtering and post-validation,
forbids L3 difficulty downgrades or policy/budget/gate mutation, records an
immutable decision receipt for every call, and falls back deterministically to
`RequestPause(wait)` + `EscalateOnce` on any outage, 401/402/429/5xx, timeout,
empty/malformed JSON or out-of-set candidate ID. Progression follows measured
gates `R0` (offline replay ≤ $0.02) → `R1` (live `Suggest`) → `R2` (low-risk
auto-switch) → `R3`. Separate Slice 5 `supervisor.behaviour_eval` (non-Claude,
non-Antigravity) stays off by default until passing the 118+118 offline study.

- Verified-by: manual:planned for Slice 2/5 — fake-HTTP 401/402/429/503/timeout/empty-JSON/hallucinated-ID fallback tests, anonymization & no-Machine-credential-read tests, R0 offline replay report, and Slice 5 118+118 study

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

1. **Pack, strategy & rollback suite (`bun test contracts/actor-sdk-v1/session-supervisor-pack/`):**
   P0–P3 precedence, ordered 4-step policy thresholds, easy+strong-only &
   hard+weak-only guards, hysteresis & once-only switch-back, L2a parent policy
   message, unknown-code `EscalateOnce`, stale `expectedFacts`, Pack N+1 → N
   rollback.
2. **Rust Core, AccountSwitchGate, Top Supervisor & crash suite:** L0
   `NeverGrantableCeiling`, global direct/multi-hop anti-rotation, 12-session
   3 s coalescer & single group-plan escalation, difficulty derivation &
   L3-no-downgrade guard, fake-HTTP Top Supervisor (401/402/429/503/timeout/
   empty-JSON/hallucinated-ID → deterministic `wait` + `EscalateOnce`),
   anonymization, S2 bound-prompt crash recovery, irreversible `machine_advanced`
   settlement, Hub→Actor move fencing and Fork/Clear/Trash/Delete tests.
3. **Fake-only Claude `C1`–`C10` & Stage 4 OVH suite:** all 10 fake-only tests
   (`claude_c1`..`claude_c10`), fake-OVH `PassthroughBaseline`, default+named
   account unification, ACP v2 retry audit, zero live Anthropic traffic.
4. **Offline replays (R0 & Slice 5):** R0 ≥ 50 real+adversarial facts-only
   strategy replay (≤ $0.02 total) before R1; Slice 5 118+118 blind study
   before enabling `supervisor.behaviour_eval`.

- Verified-by: check:docs-index-check
- Verified-by: manual:specification verified with `vasco spec check --base=origin/main --strict`, `vasco spec check-diff origin/main..HEAD` and `just docs-index-check`

## Open Product Questions for the Owner

*(Already settled: product name **Supervisor** / `session-supervisor` /
`supervisor:<session_id>`, off by default, delegation stays on `session_id`,
OVH `claude-code` allowed with strict protection, **every vendor including
Antigravity** eligible for cross-vendor switching with zero intra-vendor
rotation, ordered 4-step reset/headroom/scarcity/capability/hysteresis strategy,
and configurable Top Supervisor defaulting to DeepSeek API.)*

1. **Claude admission threshold & pacing defaults (`C3`, `C5`):** Accept the
   `[ASSUMPTION]` defaults of **`≤ 75%` 5-hour / `≤ 80%` weekly** admission
   thresholds, **at most 1 automatic inbound switch per fresh 5-min usage
   observation**, and **≥ 60 s spacing, max 6/hour (60 s quiet window)**?
   *Recommendation:* Accept these owner-tunable defaults; they prevent
   out-of-date bursts against Claude's short window at the trade-off that a
   4–6 session failover takes ~20–30 minutes across regular collector cycles.
2. **Paid API work targets & `matrix-pi-anthropic`:** Keep paid API-key work
   Agents (`deepseek-harness`, `matrix-pi-deepseek`, `matrix-pi-openai`) strict
   owner-listed opt-in with a warning chip, and keep `matrix-pi-anthropic`
   outside automatic Claude switching initially?
   *Recommendation:* Require explicit listing with a warning chip and start
   Slice 3a with OVH `claude-code` only to avoid surprise API bills and keep
   unbenchmarked paths separate from native OVH protection.
3. **Top Supervisor secondary API & L2b parent-LLM consultation:** Configure a
   secondary plain API provider for L3 right away (or keep DeepSeek primary +
   deterministic `wait` fallback only), and keep L2b warm-parent LLM questions
   off by default (using zero-LLM L2a parent policy state only)?
   *Recommendation:* Start with DeepSeek primary + deterministic `wait`
   fallback and L2a-only parent escalation; adding a second API key or L2b
   opt-in later requires zero protocol changes.
4. **Slice 5 behaviour study (`supervisor.behaviour_eval`):** Approve running
   the separate 118+118 blind offline study on `deepseek-flash` (facts-only
   default, $0.02/day cap, non-Claude/non-Antigravity) once Slice 2/4 land?
   *Recommendation:* Approve the offline study only when Slice 4 completes,
   keeping normal-`EndTurn` continuation strictly separate from switching.
