# Unified Multi-Provider Prompt Cache Strategy (Antigravity, Claude Code, Codex)

**Status:** Approved revision incorporating Claude Opus Max design review (`call-49rxtv1g`) and owner policy decisions (2026-12-09)
**Base commit:** `b66db1f25dd25dc00337802eec9bc3b92a61bbff` (`origin/main`)
**Scope:** Prompt-cache preservation, cold-wake cost control, and first-request observability across `antigravity`, `claude-code`, and `codex`.

---

## 1. Problem Statement & Empirical Context

Long waits (stepping away past a Provider's cache window, waiting 1–4 hours on delegated Sol/review/subagent sessions, or pausing for human OAuth/approval steps) cause 200k–780k uncached input token spikes when a session resumes. Because Provider-side prompt caches live on the upstream Provider and expire without matching prefix traffic, Matrix combines four ordered layers differentiated by each Provider's actual cache semantics, runtime hooks, and cost profile:

1. **Zero-cost correctness fixes first**: eliminate false rollover blockers, stale background-task projections, premature delegated-executor hibernation, and prefix churn.
2. **Wake-time Context Rollover (`context_rollover`)**: pay zero tokens while idle; when a wake arrives past the effective cache window, start a fresh native context with a bounded deterministic digest and on-demand history lookup via Matrix MCP.
3. **Accurate first-request observability & UX transparency**: separate cold first-request writes from normal multi-step suffix growth, expose cold-resume estimates independently of automatic rollover eligibility, and adapt thresholds as Providers evolve.
4. **Selective active-wait Keep-Warm (strictly gated, last resort)**: only while real background/delegated work is actively progressing, never during idle time, never poisoning native transcripts or `context_rollover::digest()`, and always bounded by economic circuit breakers.

### 1.1 Historical Baseline & Post-2026-12-08 Re-Baseline Requirement

30-day Workshop `turn_cache_facts` (`inclusive_input_tokens >= 80k`, non-renewed, non-compacted) established the macro decay shape:

| Provider | `<5m` warm baseline (uncached/turn) | `30–60m` | `60–120m` | `2–6h` | `>6h` | Current `session_cache_events` (14d) |
| --- | --- | --- | --- | --- | --- | --- |
| **Claude Code** | 98.8% (21.6k) | 98.4% (32.0k) | **88.8% (104.5k cliff)** | 83.1% (116.9k) | 83.9% (183.3k) | 14,233 `attempt:` events + 237 `ttl_observation` |
| **Antigravity** | 94.4% (149.0k) | **88.8% (339.3k)** | **83.1% (357.7k)** | 75.7% (525.2k) | 77.0% (389.1k) | 517/517 `ambiguous` (turn-aggregate only) |
| **Codex** | 95.1% (55.7k) | 95.1% (192.7k) | **95.7% (125.6k warm)** | **92.8% (233.1k)** | **71.6% (342.2k cliff)** | 8/8 `ambiguous` (lacks wake first-request attribution) |

**Measurement caveats identified in review (`call-49rxtv1g`):**
- Turn-level totals include normal multi-request suffix growth within a turn (`<5m` warm turns already average 149k uncached on Antigravity and 55.7k on Codex). All future phase ranking must measure **excess uncached tokens over a matched `<5m` warm baseline** (same Provider, wake origin, and request count) or **first-request uncached tokens only**.
- The 30-day window spans three recent fixes that landed on 2026-12-05..08: Antigravity split-execution prefix stabilization (`53a053c57`, `projection.mjs` now emits only the repo root), Antigravity `120m -> 60m` default (`dcf45ddaf`), and delegated executor 30m hibernation (`3c24029ee`). Re-baseline on post-2026-12-08 data after Phase 0 + Wave 1 deploy.

### 1.2 Root Causes of Missed Rollovers & Avoidable Cold Wakes

Production forensics and code review (`call-49rxtv1g`) identified five concrete defects:

1. **Stale Antigravity one-shot `schedule` timers (`direct-native-pins.mjs`)**: never settled after firing, keeping `worker_pins > 0` and `background_tasks > 0` forever and blocking rollover. *(Fixed in Phase 0.)*
2. **Synchronous exits of `run_command(IsDaemon: true)` (`direct-native-pins.mjs`)**: `Command exited with code N.` left daemon tasks `running` forever. *(Fixed in Phase 0.)*
3. **Superseded dead `worker_incarnation` task rows (`store/worker_tasks.rs`, `session_tasks/projection.rs`)**: stayed `worker_exited = 0` and projected as `Status::Running`. *(Fixed in Phase 0.)*
4. **Completion-notice 2-second `background_tasks` projection race (`rollover.rs:121-129`, `session_tasks.rs:373-411`)**: `ordinary()` requires `meta.background_tasks == 0`, which is only updated by a 2-second polling loop. When a managed call, background command, or durable subagent finishes and immediately dispatches its completion notice milliseconds later, `rollover::before_dispatch()` reads stale `background_tasks > 0` and skips renewal with `not_eligible` — forcing cold wakes on nearly every >TTL call/review/subagent completion. *(Fixed in Wave 1.)*
5. **Delegated executor 30-minute hibernation (`rollover.rs:410-417`)**: `hibernation_thresholds` unconditionally hibernates unwatched delegated executors after 30 minutes regardless of Provider TTL or context size, discarding Codex's WebSocket backend routing and forcing cold resumes on planner follow-ups between 30m and TTL (up to 4h on Codex, 60m on Claude). *(Fixed in Wave 1.)*

*(Note: `session_provider_updates.rs` already floors fleet auto-updates at `max(plugins.auto_update_idle_after, recommended_idle_minutes)` with `worker_pins == Some(0)`, so no redundant fleet auto-update cache gate is needed.)*

---

## 2. Multi-Strategy Architecture (4 Ordered Layers)

### Layer 0 — First-Request Observability & Re-Baseline

1. **Codex**: reuse the existing `codex-otlp-http-v1` per-request telemetry lane rather than building a second extraction path; project first-request wake cache-read / uncached tokens into `session_cache_events` segmented by wake origin (`owner`, `call-notice`, `peer-notice`, `wakeup-timer`) and resume kind (`live_worker`, `native_resume`, `renewed`).
2. **Antigravity**: retain `cowboy.provider.turn_diagnostics`, add passive first-request / wake-gap attribution on post-12-08 traffic, and optionally run low-frequency controlled TTL reads via official `agy` ACP across `40m / 80m / 120m` intervals (separating fixed vs sliding TTL, per owner decision 2026-12-09).
3. **Claude Code**: keep existing 14k+ attempt-level `session_cache_events` and `cache.heartbeat_report`, and track `target-skills` / MCP prefix stability across remote restarts.

### Layer 1 — Zero-Cost Reliability & Prefix Hygiene (Phase 0 + Wave 1)

1. **Phase 0 (complete on integration branch)**:
   - `DeliveryControls v2` draining capability gate so old workers never fail active-turn steers with `HOLD UNCONFIRMED`.
   - Settle synchronously exited Antigravity daemons and expired one-shot `schedule` timers (anchored to registration completion time + grace window).
   - Retire `session_worker_task_observations` from superseded worker incarnations.
2. **Wave 1 (in flight via Codex Sol)**:
   - **Synchronous task-projection refresh for completion notices**: in `rollover::before_dispatch()`, when `is_tracked_notice_cmid(cmid)` and `meta.background_tasks > 0`, synchronously recompute `session_tasks::refresh_session_projection()` before checking `ordinary()`.
   - **Provider-aware delegated executor retention**: keep unwatched delegated executors with verified `context_used >= min_context_tokens` alive for `max(30m, warm_window)` (240m Codex, 60m Claude/Antigravity, 360m DeepSeek) while still yielding to host memory reclaim; keep 30m fast hibernation for small/stale contexts.
   - **Independent UI cold-resume projection**: expose additive `cold_resume_estimate` (`likely_cold`, `threshold_minutes`, `context_tokens`, `context_stale`) and `renewal_blocked_by` (`fork | background | live_worker | no_preset | disabled | ineligible`) on `GET /api/sessions/{id}/context-rollover`, and render non-destructive cold-resume warnings in Web UI without ever force-renewing forks or active pinned workers.

### Layer 2 — Context Rollover Coverage & Threshold Calibration (Phase 2)

1. **Why Rollover dominates pre-expiry compaction**:
   - Native `/compact` (`idle-compaction.mjs` already disables ACP pre-expiry compaction under Matrix turn ownership) pays a full context read + output-priced summary *before* knowing whether a wake will arrive, produces a new prefix that still expires after one TTL, and is lossy/irreversible.
   - Wake-time rollover costs **0 tokens while idle** and preserves full lossless history via Matrix MCP (`sessions.search` / `sessions.history` / cheap `context_ask`).
2. **Codex 240m default promotion**:
   - Currently `default_idle_minutes("codex")` is `None` (`240m` is shadow/recommended only). Promote Codex to a `240m` default once shadow decision telemetry (`rollover.rs:877-945`) and post-Wave-1 first-request metrics confirm net savings on `>4h` wakes.
   - Evaluate Codex's native `prompt_cache_options.ttl` knob before considering any Matrix-side keep-warm.
3. **Detached target background commands (Option A, conditional on telemetry)**:
   - Only if post-Wave-1 `cowboy.context_rollover.decision` logs show legitimate detached `cowboy-background.slice` commands materially blocking renewal, decouple them from `rollover::ordinary()`.
   - Reject in-worker renewal (Option B): `forget_dormant_context` requires dormancy (`supervisor.rs:1216-1233`) and restart restore would race lagging worker snapshots.
4. **Agent-scheduled wakeups**:
   - Audit `WAKEUP_PREFIX` and native Antigravity timers firing past TTL; decide per wake kind whether bounded renewal should apply.
5. **Antigravity threshold calibration**:
   - Keep `60m` default until post-12-08 first-request data and optional low-frequency `40/80/120m` `agy` ACP probes establish the real miss probability curve; derive any adjustment from expected cost (`P(miss) * context_size > fresh_context_cost + readback_cost`).

### Layer 3 — Provider-Specific Strategy Matrix & Optional Active-Wait Keep-Warm (Phase 3)

| Wait Scenario | **Claude Code** | **Antigravity** | **Codex** |
| --- | --- | --- | --- |
| **S1: Short wait (`< TTL`)** | Natural wait (0–60m, ~98.4% warm) | Natural wait (0–45/60m) | Natural wait (0–240m, ~95.7% warm) |
| **S2: Active delegated executor (`30m..TTL`)** | Provider-aware 60m retention (Wave 1) | Provider-aware 60m retention (Wave 1) | Provider-aware 240m retention (Wave 1) |
| **S3: Active background/delegated wait crossing TTL** | Rollover at completion notice (Wave 1 fixed); optional Phase 3 **transport-level exact-request replay** only if net-positive | Rollover at completion notice (Wave 1 fixed); optional Phase 3 low-frequency opt-in `agy` ACP keep-warm *only if* sliding TTL & transcript-clean path are proven | Natural wait up to 240m; evaluate native `prompt_cache_options.ttl`; rollover past 240m once promoted |
| **S4: Unattended idle (no active background work)** | Never keep-warm; auto rollover at 60m | Never keep-warm; auto rollover at 60m | Never keep-warm; auto rollover at 240m (after Phase 2 promotion) |

**Strict technical invariants for any Phase 3 Keep-Warm:**
- **Never use native ACP turns with `PreToolUse` deny on Claude Code**: `session-heartbeat.md` §11 proved that native turns either mutate the tool prefix (breaking cache), append denied tool calls to the transcript, trigger hook injections/compaction, reset idle clocks, or overwrite `context_rollover::digest()`'s last reply.
- **Claude Code Phase 3 requires transport-level exact-request replay** (modelled on the DeepSeek gateway in `docs/architecture/04-providers.md:343-358`: replays the exact last request with minimal output, never enters ACP/transcript/queue, revoked immediately on config change or hibernation, plus §11 Phase B expiring reclaim lease, scheduling from request start, no retries, persisted spend caps, and high-risk review).
- **Antigravity Phase 3 (owner decision 2026-12-09)**: official `agy` ACP low-frequency probing and opt-in active-wait keep-warm are permitted by owner policy (no blanket ban), but still require proving (a) sliding TTL via `40/80/120m` reads, (b) a transcript/digest-safe zero-tool touch, and (c) positive rolling net token savings.
- **Single policy precedence & automatic demotion**: keep any machine-written economic circuit-breaker demotion in dedicated DB state (with reason and expiry), never mutating owner preferences; expose state via `sessions.context_rollover*` and bump the rollover policy epoch on change.

---

## 3. Execution Order

| Stage | Deliverables | Status |
| --- | --- | --- |
| **Phase 0** | `DeliveryControls v2` draining gate + Antigravity sync daemon & one-shot timer settlement + superseded `worker_incarnation` retirement + component release `3.213.0` | Rebased on `b66db1f25`, reviewed (`call-0gjv9n3n`), ready for Wave 1 merge |
| **Wave 1** | 1) Completion-notice 2s `background_tasks` race fix (`sess-dbjhpapw`)<br>2) Provider-aware delegated executor retention (`sess-dbjhpapw`)<br>3) Backend + Web UI independent `cold_resume_estimate` & `renewal_blocked_by` (`sess-dbjhpapw`, `sess-dms2ttrc`)<br>4) Docs & Antigravity policy alignment (`requirements.md`, `models/cache-and-telemetry.json`) | In flight |
| **Phase 2** | 1) Post-12-08 warm-excess re-baseline + Codex `codex-otlp-http-v1` wake attribution<br>2) Codex `240m` default promotion (shadow-gated) + native `prompt_cache_options.ttl` evaluation<br>3) Optional low-frequency `agy` ACP `40/80/120m` TTL probe & expected-cost calibration<br>4) Option A detached background-command decoupling (only if logs show real impact) | Planned after Wave 1 soak |
| **Phase 3** | Optional active-wait keep-warm: Claude transport-level exact-request replay (high-risk review) and/or transcript-safe low-frequency Antigravity keep-warm if Phase 2 proves net value | Gated on Phase 2 evidence |
