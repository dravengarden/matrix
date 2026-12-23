---
description: Source evidence, Workshop live counts, codebase citations and external references backing chg-vhhvwz.
---

# Appendix — Evidence, Codebase Citations & External Sources (`chg-vhhvwz`)

Supporting evidence for [spec.md](spec.md). All code citations verified against
Matrix `origin/main` `b6a9099b255196ed8be543644110bb0271904a31` and
`origin/matrix/hub-sunset-plan` `9473134ed`. Zero live credentials were read
and zero paid API calls were made.

## 1. Codebase & Specification Grounding

| Area | Verified File / Spec Citations | Key Fact Governing `spec.md` |
| --- | --- | --- |
| **Actor runtime & ledger** | `components/server-runtime/src/actor_runtime/{mod,driver,scheduler,turn,effects}.rs`, `components/store/src/actor_ledger/{ledger,delivery}.rs`, `specs/changes/chg-zvd8v2-actor-abi-v1/spec.md` | `driver.rs` runs `BATCH = 16` actors (≤ 1 delivery/actor/batch, `MAX_ATTEMPTS = 10`, non-FIFO on retry); `delivery.rs:152-185` binds uncreated recipients to sender's component (fixed in Hub Sunset Stage 1); `ledger.rs:413-446` aborts sender on deleted recipient (`"undeliverable"` in Stage 1); `seen_ops` has 30-day TTL (`ledger.rs:14-16`); `turn.rs:89-155` may re-evaluate Pack turns on rollout/rollback; `scheduler.rs:212` enforces Class 3 `Unverifiable` + 1-at-a-time + `PROMPT_SPACING = 30s` whenever `sends_prompt() == true`; `server.rs:933-943` starts actors with `Default::default()` handlers today. |
| **Hub Sunset stages** | `origin/matrix/hub-sunset-plan`: `specs/changes/chg-n24pzc-hub-sunset/{spec,inventory}.md` | Stage 1 (`matrix/ledger-volume`): Log emptying, `"undeliverable"`, prefix routing; Stage 2: Rust `session-rules`; Stage 4 (`matrix/claude-safety`): fake-Studio `PassthroughBaseline` & command-count gate; Stage 6: transcript inbox; **Stage 7:** non-Claude `session:<id>` actors; **Stage 8:** Claude `session:<id>` actors; Stage 10: domains (accounts/quota); Stage 11: Hub deletion. Workshop active sessions: p50 3, p99 9, max 16/min (~2,386 turns / 7 d). |
| **S1 / S2 / S3 session agents** | `specs/architecture/session-agents.md`, `specs/changes/chg-y04py9-session-agents-and-work-ownership/spec.md:106-145`, `specs/changes/chg-0hf36e-session-owned-work-s3/spec.md`, `src/core/session_agent_advance.rs:60-85` | S1 and S3 core (`session_work`, durable `peer_notices`, admission locks) are shipped on `main`. `reserve_agent_advance` currently requires `Status::Exited && state.queue.is_empty()` — S2 must relax `queue.is_empty()` for unclaimed pre-dispatch prompts. `chg-y04py9` Invariant 3 and `chg-dn35k8:228-237` restrict S2 switching to **owner-interactive sessions** (forbidding managed calls, delegated and orchestrated children). |
| **Accounts, holds & Claude gaps** | `components/store/src/account_controls.rs`, `account_controls/quota_hold.rs`, `components/server-accounts/src/server/provider_accounts/controls/{quota,reconcile}.rs`, `controls.rs:484-488`, `components/machine/src/account_admission/policy.rs:36-52`, `plugins/claude-code/{USAGE.md,provider.json:218-226}`, `src/acp.rs:3698-3785,4805-4846`, `src/acp_v2.rs:1103-1128`, `docs/claude-refusals.md` | `provider_account_controls` already enforces monotonic severity raises, person-only release and `stops_units()`. `reconcile.rs:68` (`named_only`) is fixed on prerequisite branch `matrix/claude-account-hold`. `controls.rs:484-488` (`governed()`) distinguishes default vs named Claude accounts (unified in `AccountSwitchGate`). `account_admission/policy.rs:36-52` defaults to `Concurrent` without explicit policy. Existing Claude usage collector polls every 5 min with `stale` marker (`USAGE.md:47-51`, `usage.js:155-160`). `docs/claude-refusals.md` shows 11/12 follow-ups refused after initial refusal and trailing native `Busy -> Running`. |
| **Task notifications & signal codes** | `docs/task-notifications.md:26-82`, `components/store/src/store/task_notifications.rs:61-71,370-376`, `components/server-runtime/src/server/notifications.rs:124-286`, `specs/architecture/failure-signals.md` (`req-fs1rpk`..`req-fs8gmv`) | `notification_intents` already provides durable deduplicated owner notifications (`input` / `failure` / `completion`) with re-check before Web Push send. `observability/signal-codes.toml` generates typed Rust+TS signal codes, sanitized fields, daily digests and 7-day post-fix recurrence confirmation. |
| **Delegation, reminders & context** | `components/server-agent-api/src/server/agent_api/control/delegate.rs:239-277`, `components/server-runtime/src/server/peer_notices.rs:53-71`, `src/session_context_digest.rs`, `docs/context-rollover.md`, `components/server-runtime/src/server/managed_calls/coordinator/turn_budget.rs` | `owns` in `delegate.rs` is brief text, not runtime filesystem enforcement. `peer_notices.rs` owns 2 m approval, 15 m offline, 30 m idle (`MAX_REMINDERS=3`) and 60 s crashed-queue checks. `session_context_digest.rs` builds ≤ 10 KiB local Rust digests with zero provider RPCs. `turn_budget.rs` enforces Rust-owned budgets. |
| **DeepSeek & model catalog** | `models/{prices.toml,report.md,routing.json}`, `components/store/src/supply_descriptor/{deepseek.json,mod.rs}`, `src/supply/custody.rs:74-120`, `components/server-runtime/src/server/doc_translation/openai_compat.rs`, `plugins/{deepseek-harness,matrix-pi-deepseek,claude-deepseek,codex-deepseek}/`, `specs/changes/chg-67vhzn-p9-extensible-providers-unified-pi/spec.md:149-170`, `specs/domains/doc-translation.md` (`req-9d4t6e`) | `deepseek-harness` and `matrix-pi-deepseek` support Split `jsonrpc_v1`; `claude-deepseek` and `codex-deepseek` are colocated-only. `models/report.md` has zero scored coding/review benchmarks for DeepSeek V4.1 Flash. `supply_descriptor/deepseek.json` + `custody.rs` provide Service-owned `deepseek-api-key-v1` vault under paid-API default-deny (`chg-67vhzn`). `doc_translation/openai_compat.rs` proves stateless `reqwest` JSON-mode (`thinking: disabled`) calls without reading Machine credential files (`req-9d4t6e`). |

## 2. Hawk Live Store Counts & Root-Fix Triage (2026-12-22, Read-Only)

Source: Workshop `runtime_incidents`, `managed_agent_calls`, `peer_notices`,
`background_commands`, `provider_account_controls`, `events` (counts only, no
conversation text; 45-day window = **1,264 sessions, 6,129 turn ends**:
`EndTurn` 6,036, `Cancelled` 72, error **21 (< 0.4%)**).

| Family | Observed Count (Window) | Disposition & Evidence |
| --- | --- | --- |
| **Normal `EndTurn` → short "continue / status"** | **118 / 134** short prompts (67 Antigravity, 51 Claude Code; median 10 m, p90 186 m; +9 after `Cancelled`, 3 after crash) | **Offline study only (Slice 5):** counts cannot separate early stop from decision wait or new task; 100% of samples are on Claude (`C9`) + Antigravity (`req-9d9b13`). |
| **Quota exhaustion & rate limits** | Antigravity `rate_limited` 7 (6 sess, 12-19); all-time `resource_exhaustion` 12. **Hidden gap:** Claude short 429s sleep silently under `CLAUDE_CODE_RETRY_WATCHDOG` (`docs/claude-stream-recovery.md`) and Codex `usageLimitExceeded` landed in generic crash/error text (`web/src/crashDetail.test.ts`). | **Primary Supervisor capacity case (Slices 1–3)** after normalizing Codex/Claude quota signals into `signal-codes.toml` + `QuotaHolds`. |
| **Restarts, disconnects & uncertain target effects** | Restart cut-off 64 (56 sess, 12-22); dropped delivery draft 21; pre-handoff return 21; `process/{terminate,start,read}` unknown 48/25/18 (11-29/30); remote stop unconfirmed 75 (11-17) | **Always-on Core + Root fixes** (L1/L1b/L1c/L2 receipts, `docs/uncertain-effect-recovery.md`, Hub Sunset Stage 6 `D` + inbox). Never auto-replayed by Supervisor. |
| **Silent crashes & historical adoption/purge/MCP bugs** | `Runtime crashed without diagnostic detail` 27 (17 sess, 12-22, `background_jobs.rs:277`); SIGTERM 13; broken pipe 4; adoption 57; purge 49; admission 32; invalid MCP 12 | **Root fixes (NOT Supervisor):** populate exit/signal/OOM/pre-effect fields on `Status::Crashed`; separate expected refusals from errors. |
| **Auth / credentials expired** | `Claude Code credentials expired` 36 (2 sess, 12-06); managed call `authentication_required` 1 | **Prerequisite `matrix/claude-account-hold` + Person:** hold whole account immediately to eliminate 36× storm; never auto-login. |
| **Provider safety refusals** | `provider safety flag` 3 (3 sess, 12-20); all-time `provider_refusal` 4 (+ 9 in `docs/claude-refusals.md`) | **Core hold + Person (`C8`):** never retry, never move across Providers. |
| **Permission waits & refused commands** | 185 answered permissions (median 104 s, p90 20 m); 106 command refusals in 1 sess (`hibernation.rs:221-237`) | **Human governance + Root fix** (suppress repeated hibernation/command noise during open permission). |
| **Managed calls, delegation notices & background cmds** | Calls: 729 completed, 45 failed (`policy_refused` 15, `no code` 6), 6 cancelled; Notices: 501 consumed, **8 `turn_not_completed`**; Bg cmds: 20 failed, 12 completed, 3 interrupted | **Root fix** (eliminate `no code` on failed calls) + **Slice 4 Supervisor rules** (`missing_evidence`, `unhandled_work`). |

## 3. External Primary Sources

- **Supervision trees & fault tolerance:**
  [Erlang/OTP Supervisor Behaviour & Maximum Restart Intensity](https://www.erlang.org/doc/system/sup_princ.html),
  [Akka Typed Fault Tolerance](https://doc.akka.io/libraries/akka-core/current/typed/fault-tolerance.html),
  [Temporal Child Workflows & `ParentClosePolicy`](https://docs.temporal.io/child-workflows),
  [LangGraph Supervisor (`langgraph-supervisor-py`)](https://github.com/langchain-ai/langgraph-supervisor-py),
  [AutoGen Magentic-One](https://microsoft.github.io/autogen/stable/user-guide/agentchat-user-guide/magentic-one.html).
- **Circuit breakers & model gateways:**
  [Martin Fowler — CircuitBreaker](https://martinfowler.com/bliki/CircuitBreaker.html),
  [Resilience4j](https://resilience4j.readme.io/docs/circuitbreaker),
  [LiteLLM Routing](https://docs.litellm.ai/docs/routing) &
  [Reliability](https://docs.litellm.ai/docs/proxy/reliability),
  [OpenRouter Fallbacks](https://openrouter.ai/docs/guides/routing/model-fallbacks),
  [Portkey](https://docs.portkey.ai/docs/product/ai-gateway/fallbacks),
  [Cloudflare AI Gateway](https://developers.cloudflare.com/ai-gateway/configuration/fallbacks/).
- **Anthropic policies & error contracts:**
  [Consumer Terms](https://www.anthropic.com/legal/consumer-terms),
  [Commercial Terms](https://www.anthropic.com/legal/commercial-terms),
  [Usage Policy (AUP)](https://www.anthropic.com/legal/aup),
  [Claude Code Legal & Compliance](https://code.claude.com/docs/en/legal-and-compliance),
  [Refusals & Fallback](https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback),
  [Errors](https://platform.claude.com/docs/en/api/errors),
  [Rate Limits](https://platform.claude.com/docs/en/api/rate-limits).
- **DeepSeek API docs, terms & status history:**
  [Pricing](https://api-docs.deepseek.com/quick_start/pricing/),
  [Rate Limits & Isolation](https://api-docs.deepseek.com/quick_start/rate_limit/),
  [Error Codes](https://api-docs.deepseek.com/quick_start/error_codes/),
  [JSON Output](https://api-docs.deepseek.com/guides/json_mode/) (warns `json_object` may return empty/whitespace content even with `finish_reason=stop`),
  [Context Caching](https://api-docs.deepseek.com/guides/kv_cache/) (disk prefix cache retained hours–days; no official ZDR; PRC storage),
  [Open Platform Terms §4](https://cdn.deepseek.com/policies/en-US/deepseek-open-platform-terms-of-service.html),
  [Statuspage (`status.deepseek.com`)](https://status.deepseek.com) &
  [2026-10-15 4 h 52 m V4 Pro / V4.1 Flash outage](https://status.deepseek.com/incidents/7116348214287) (+ 3 h outage 2026-09-14, degradation 2026-12-17/18).
- **Other vendor error contracts:**
  [OpenAI Errors](https://platform.openai.com/docs/guides/error-codes),
  [OpenAI Rate Limits](https://platform.openai.com/docs/guides/rate-limits),
  [Google Cloud Errors](https://cloud.google.com/apis/design/errors),
  [Gemini Troubleshooting](https://ai.google.dev/gemini-api/docs/troubleshooting).

## 4. DeepSeek Adviser Cost Math & Offline Benchmark Protocol (Slice 5)

**Pricing (`models/prices.toml`, `deepseek-flash` / `DeepSeek-V4.1-Flash-1214`):**
Peak (`01:00–04:00`, `06:00–10:00` UTC Mon–Fri excl. Chinese holidays): **$0.30/1M**
input miss, **$0.006/1M** cache hit, **$1.20/1M** output (50% off off-peak;
concurrency cap 2,500; `deepseek-v4-pro`: $1.32/$0.044/$3.96, cap 500).
Conservative cache-miss estimate (1,500 input + 128 output tokens, `thinking: disabled`, zero tools):

| Daily Calls | Off-Peak Daily Cost | Peak Daily Cost | Notes |
| --- | --- | --- | --- |
| 1 call (unit) | $0.00030 | $0.00060 | 1,500 in + 128 out (`thinking: disabled`) |
| 3 / day | $0.00091 | $0.00181 | ~118 cases / 45 d scale |
| 20 / day (initial host cap) | $0.00604 | $0.01207 | Fits inside **$0.02/day** Rust cap (session cap: $0.002/day, 2 calls) |
| 100 / day (stress) | $0.03018 | $0.06036 | ~100× fewer tokens than legacy `superagent` (~222k tokens/eval) |

**Offline blind benchmark (Slice 5, required before live `record_only`):**
- **Dataset:** All 118 normal-`EndTurn` short-continue cases + ≥ 118 matched
  non-continued control turns + synthetic `waiting`/`done`/`unfinished`
  counterexamples, split by session/root-task, seeing **only** pre-turn state
  (never later follow-ups). Double-blind labeled into `{done, waiting,
  unfinished_authorized, status_or_new_request, unknown}`.
- **Arms:** (1) Deterministic rules baseline, (2) `deepseek-flash` (facts-only
  AND facts + ≤ 500-token redacted tail ablation), (3) 1 authorized non-Claude
  alternative (e.g. `openai/gpt-6-luna` at $0.10/$0.50).
- **Pass gates:** **0** real `waiting`/cancelled/refused/unknown cases marked
  continuable; `possibly_unfinished` precision **≥ 95%**; **≥ +10 pp** gain
  over deterministic baseline; valid `JudgeOutputV1` JSON **≥ 98%**; p95
  latency **≤ 10 s**. Unless redacted tail proves a clear gain over facts-only,
  never transmit conversation text.

## 5. Switching Strategy Threshold Grounding, Assumptions & R0 Replay Matrix

Empirical anchors vs explicit `[ASSUMPTION]` extrapolations backing the
exhaustive decision table in [spec.md](spec.md):

| Parameter | Value in `spec.md` | Evidence Status & Source |
| --- | --- | --- |
| Interactive wait cutoff (small/cold) | **≤ 15 min** `[ASSUMPTION]` (grey zone 15–60 m; > 60 m switch) | **Extrapolated `[ASSUMPTION]`** informed by `history-facts.md` (185 answered permissions: median 104 s, p90 20 m; 118 short prompts: median 10 m) and `account_controls.rs:32` (`DEFAULT_RATE_LIMIT_MS = 1 h`). Compared vs `10 m` and `25 m` in R0 replay. |
| Warm large-context cutoff & TTL | **≥ 80k tokens**, wait **≤ 45 m** `[ASSUMPTION]` while `idle + reset ≤ TTL` (**60 m** Claude/Antigravity, **240 m** Codex) | **Measured** `80k` cutoff & TTLs (`docs/context-rollover.md`: 336k–420k cold vs 40k warm; `models/cache-and-telemetry.json`: Antigravity 60 m, Codex 240 m). The `45 m` split inside `60 m` (and `120 m` Codex grey ceiling) is **`[ASSUMPTION]`**, compared vs `30 m`/`55 m` in R0. |
| Non-Claude admission headroom | **≥ 20%** (`easy`/`routine`), **≥ 30%** `[ASSUMPTION]` (`hard`), snapshot **≤ 15 m** fresh | **Measured/established:** `20%` (`docs/review-routing.md:152` `quota_ample`), `15 m` freshness (`session_supervisor/snapshot.rs:17`). **`30%` for `hard`** is **`[ASSUMPTION]`** (informed by `models/routing.json` `opus:high` 2.4M token median vs `analysis` 59k), compared vs `20%` and `35%` in R0. |
| Scarcity aggregation & margins | Scarcest window wins (weekly vetoes short surplus); `scarce_weekly`: `reset > 48 h` & (`rem < time_left` or `< 40%`) `[ASSUMPTION]`; `expiring_surplus`: `rem > time_left + 15%` & `≤ 24 h` (or 5h `≥ 40%` & `≤ 2 h`) `[ASSUMPTION]` | Linear pace check (`remaining >= remaining_time_percent`) from `docs/review-routing.md:152` across 5h (`300 m`) and weekly (`10080 m`) windows; `40%`/`48 h`/`15%`/`2 h` margins are **`[ASSUMPTION]`** tested with labelled boundary cases in R0. |
| Close-tie cutoff & `reset ≤ 4 h` wait | `≤ 10%` remaining gap `[ASSUMPTION]`; `4 h` wait for over-provisioned scarce targets `[ASSUMPTION]` | **`[ASSUMPTION]`**, tested with labelled boundary cases in R0. |
| Hysteresis `min_stay` / `pair_cooldown` | **15 m or 2 turns** `[ASSUMPTION]` / **30 m + post-reset** `[ASSUMPTION]` | **`[ASSUMPTION]`** informed by `history-facts.md` (10 m median gap) and `docs/context-rollover.md` cold-write cost. |
| R0 offline replay budget | **≤ $0.02** across Workshop history + ≥ 50 pre-labelled scenarios | Only `escalate_l3` cases invoke DeepSeek: ≤ 25 calls × ~900 in / 140 out tokens on `deepseek-flash` peak ($0.30/$1.20 per 1M) ≈ **$0.011** worst-case cache miss (**~$0.006** off-peak). |

**R0 replay tool & corpus (`tools/replay-supervisor-strategy.ts`):** Reads a
read-only snapshot of Workshop Store (`runtime_incidents` quota/rate-limit windows
and `provider_account_controls`) plus **≥ 50 independently pre-labelled
scenarios** (expected answers authored before running the policy, covering
boundary cases around `15 m`/`45 m`/`60 m`, `20%`/`30%` headroom, weekly
scarcity vetoing 5h surplus, scarce `T2` for `easy`, warm grey zone, close ties,
hard+weak-only, Claude hold/auto-pause, multi-hop rotation, source-hold expiry
and DeepSeek faults) and compares `default`, `aggressive` and `conservative`
threshold profiles on standstill delay, scarce-quota consumption and subsequent
exhaustion risk.
