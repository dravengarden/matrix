# Planner heartbeat: keep a waiting planner's prompt cache warm

Status: design, revision 3 (2026-12-04). Heartbeat **sending is gated**:
phase A (wait on spawn, measurement, shadow accounting, adapter feasibility)
ships first; phase B (sending heartbeats) is enabled per Provider only when
phase A proves it is enforceable and profitable (section 11).

## 1. Problem

A planner session (typically Claude, 0.3-0.7M tokens of context) delegates
work to executor sessions and ends its turn; Matrix's session completion
notice wakes it when an executor's turn ends (`docs/agent-api.md`, "Session
completion notices"). Executor work often runs 1-3 hours. Claude Code's main
thread prompt cache lives about 60 minutes
(`components/store/src/context_rollover.rs` `recommended_idle_minutes`).
A wake after the cache expired re-writes the whole context: with 1-hour
retention a cache write is priced at about 2x base input against 0.1x for a
read, so one miss on a 650k context costs about as much as 20 warm reads.
Idle rollover (`docs/context-rollover.md`) does not help here: it only runs
on an owner-authored prompt, while a notice wake is Matrix-authored.

Measured on the planner session that motivated this design: 44 turns,
98.2M cached-read tokens, 0.56M cache-write tokens, 0.25M output. A turn that
only acknowledges a notice cost one request: ~650k cached read, ~110 output.

## 2. Goal and constraints (owner, 2026-12-04)

1. No cache miss on a waiting planner's next wake when Matrix can prevent it.
2. No token spent on keeping warm unless it is expected to save more than it
   costs, and every heartbeat costs one model request with a few output
   tokens.
3. Correctness first: a heartbeat never changes what the planner decided,
   never hides or delays a real notice, and never runs work the owner did not
   start.
4. Keep-warm only while delegated background work is actually progressing.
   A planner with nothing running in the background is left alone.
5. It is not a one-off: logs and metrics must show, on a recurring check,
   that heartbeats prevent misses at a net token saving (section 6).

## 2a. Why this design (options considered)

Let `C` be the planner's context size, `r` the cached-read weight and `w` the
cache-write weight (Claude 1-hour retention: about 0.1 and 2.0 of base input).
For one wait of length `T` ending in a wake:

| Option | Extra cost of the wake | Judgment |
| --- | --- | --- |
| Do nothing | `T < ttl`: none. `T > ttl`: `(w - r)·C` (about 1.9C) | Same native context |
| Heartbeat every `ttl - margin` | `n·r·C` with `n = floor(T / (ttl - margin))` (0.1C per hour) | Same native context |
| Roll the planner over to a fresh context on a cold notice wake | small new context, plus history read on demand | Loses native context; the owner wants the planner's own judgment kept |
| Keep the turn open and block in a wait tool | same as heartbeat while the turn holds the cache, but tool-call duration limits and a blocked planner | Same native context, worse interaction |

A heartbeat chain is cheaper than one miss while `n < (w - r) / r` (about 19,
roughly 16 hours at a 50-minute cadence); delegated work typically ends in
1-3 hours (`n` = 1-3, about 0.1-0.3C against 1.9C). It is the cheapest way to
keep the planner's own context warm. Its residual waste is a chain that runs
and then ends without a wake inside the window (bounded by section 3.4) and a
heartbeat whose prefix had already changed (prevented by section 3.1 and
detected by section 3.5).

## 3. Mechanism

A **heartbeat** is a Matrix-authored prompt into an idle planner, sent just
before its prompt cache would expire, that the planner answers with `ok`.
It refreshes the cache (Anthropic cache entries are refreshed when read) and
carries a compact status digest of the planner's open watches, so the same
request also serves as a supervision check.

### 3.1 Eligibility (all must hold, re-checked immediately before submit)

- Provider is in the enabled set. Phase 1: `claude-code` only. Others run in
  shadow mode (section 7).
- The session is an ordinary owned session: not system, not a managed or
  orchestrated child, not closing, not in Trash.
- It is idle: no active turn, empty queue, nothing in flight, not paused, no
  pending Matrix notice or reminder for it, no resource or account wait.
- Its worker is live on the same worker epoch and Provider generation as its
  last turn (a restarted worker or a Provider update has already lost the
  cached prefix; a heartbeat would pay a full write for nothing).
- Delegated background work is progressing: at least one session completion
  watch it sent is open (registry or persisted `peer_watches` row) **and** its
  target is queued, dispatching or running a turn. Watches whose targets are
  idle, waiting on an approval or question for the owner, crashed or gone do
  not count: nothing will wake the planner until the owner acts, and the
  owner's own message is a normal prompt.
- `context_used >= 80_000` (the rollover threshold; below it a miss is cheap).
- Its heartbeat budget for the current chain is not exhausted (3.4).
- No predicted prefix change: if the Provider embeds the current date in its
  system prompt (Claude Code does), and the local date at the planned send
  time differs from the date of the last turn, the cached prefix will not be
  reused; skip and let the next real wake pay one write.

### 3.2 Timing

`last_request_at` is the `TurnEnd` time of the session's latest turn
(persisted, so it survives Controller restarts; a turn's final request ends
just before its `TurnEnd`). `ttl` is the effective cache lifetime:

- Start from the Provider default (`recommended_idle_minutes`, 60 for Claude).
- Claude Code can use 5-minute retention instead of 1 hour (for example while
  an account is in overage; `docs/wait-cache-observability.md`). Matrix keeps
  a per-account learned bound from turn-level cache accounting: the longest
  idle gap that stayed warm and the shortest that went cold (write above the
  3.5 threshold with an unchanged worker epoch and generation). The effective
  `ttl` is the Provider default capped by the shortest cold gap seen in the
  last 24 hours for that account, and a native overage signal, when the
  worker reports one, sets 5 minutes directly.
- If the effective `ttl` is below 15 minutes, heartbeats are not sent: at that
  cadence a chain overtakes the cost of one miss within about 1.5 hours.
  Recorded as `skipped{short_ttl}`.

Evidence so far (this planner session, Claude Opus, subscription): wakes
after idle gaps of 5-24 minutes all stayed warm (cache writes 3-56k on
0.2-13M cached reads); no gap above 24 minutes has been observed yet, so the
60-minute bound is the Provider default, not yet a measurement. Phase 1
measures it (section 6).

The heartbeat is due at

    due_at = last_request_at + ttl - margin,   margin = max(10 min, 15% of ttl)

so 50 minutes for Claude. The margin covers scheduler granularity, queue and
dispatch latency, and clock error. Any turn of the session (owner message,
notice, reminder, heartbeat) restarts the timer. The scheduler evaluates
enrolled sessions every 30 s and sends at most one heartbeat per session per
due time.

### 3.3 Content and cost

The prompt is deterministic and short (target <= 400 tokens), built only from
Controller state, so the planner needs no tool call:

```
[Matrix heartbeat 3/8] Keeping this session's prompt cache warm while you
wait. No reply is needed beyond "ok". Open watches:
- sess-…028 "T1 Tasks pane" codex sol-6-2-medium · running 1h12m · last activity 2m ago
- sess-…043 "T5 Antigravity" codex sol-6-2-medium · waiting for a tool approval 6m (only the owner can approve)
Reply exactly "ok" without tools unless something above needs a decision now;
completion notices still arrive as usual.
```

- Lines are derived from the same registry the Tasks pane uses (state,
  elapsed, last activity, pending approval or question). No reply text from
  executors is included (that arrives with the notice).
- Origin is Matrix (`heartbeat`); it never resets the scheduler's
  unattended-turn guard and is not an owner prompt (so it never triggers
  rollover).
- Client message id `session-heartbeat:<session>:<last_request_seq>`: one
  heartbeat per idle period, deduplicated by the Hub.
- Expected cost per heartbeat: one request, cached read of the context, a few
  hundred uncached input tokens, ~2 output tokens.

### 3.4 Value gate (no wasted heartbeats)

A chain starts when the planner goes idle with open watches and ends at the
next turn not started by a heartbeat (a notice, reminder or owner message),
or when no watch remains open. Within a chain:

- `k_max` bounds the number of heartbeats. Break-even is about
  `(w_write - w_read) / w_read` heartbeats per avoided miss (about 19 for
  Claude 1-hour retention with weights 2.0 / 0.1). The default `k_max = 8`
  (about 7 hours) stays well inside break-even even if subscription weights
  differ; it is configurable.
- A chain stops as soon as no watched target is progressing (3.1): all
  settled, idle, waiting on the owner, crashed or gone. It restarts only when
  work progresses again.
- After the chain stops, the planner simply goes cold; the next real wake pays
  one write, which by construction is cheaper than continuing.

### 3.5 Verification of every heartbeat

Each heartbeat turn is classified from the existing turn-level cache
accounting (`sessions.cache_metrics`, `recent_turns`):

- `warm`: `cache_write_tokens <= max(20_000, 3% of inclusive input)`.
- `missed`: otherwise. A missed heartbeat ends the chain (its write already
  re-cached the prefix, but the miss means the model of 3.1/3.2 was wrong);
  the reason is recorded (idle gap, worker epoch, generation, date) and, if
  the idle gap was within 2 minutes of `ttl`, the session's margin grows by
  5 minutes for later chains (bounded by 30% of ttl).
- `extra_requests`: the turn made more than one model request (the planner
  used tools). Recorded; three in a row disable heartbeats for that session
  and surface a diagnostic.

The wake that ends a chain is also classified (warm or missed), which is the
real success measure.

## 4. Protection from reclaim

While a session has an active chain, Session reclaim treats it like a
cache-protected session (`session_reclaim.rs` already skips
`cache_protection`), so memory pressure does not hibernate it and lose the
cache that heartbeats are paying to keep. Protection ends with the chain.

## 5. Configuration

- Service: `[sessions.heartbeat] enabled = true`, `providers = ["claude-code"]`,
  `k_max = 8`, `min_context_tokens = 80000`, `margin_minutes` (default as in
  3.2), `cost_weights` per Provider (default Claude write 2.0 / read 0.1).
- Session override: on / off / inherit, in Session Settings and through the
  existing session configuration control actions.
- Experiments: an arm of the existing experiment framework
  (`cowboy-experiments` skill) can disable heartbeats for a random share of
  eligible planners to measure the effect.

## 6. Observability and recurring verification

The mechanism is only kept on if the data keeps showing it works.

**Durable events.** A `session_cache_events` table (Postgres, or `evals.sqlite`
beside a SQLite Store, 30-day retention, included in store copy) records, per session and account:
`heartbeat_sent`, `heartbeat_skipped{reason}`, `heartbeat_classified
{warm|missed|extra_requests}` with read/write/output tokens and idle gap,
`chain_started`, `chain_ended{wake|no_progress|k_max|missed|disabled}`, and
`wake_classified{warm|missed}` for every Cowboy-notice or owner wake of an
eligible planner, with idle gap, context size and whether a chain covered it.
Controller logs carry the same events (structured, for VictoriaLogs).

**Metrics** (exposed through `sessions.cache_metrics` per session and a
service-level `cache.heartbeat_report` read for the fleet):

| Metric | Definition | Target |
| --- | --- | --- |
| Cold wake rate | eligible wakes after an idle gap > effective ttl that missed / all such wakes | < 5% with heartbeats (control arm shows the counterfactual) |
| Heartbeat precision | heartbeats in chains that ended in a wake / all heartbeats | > 80% |
| Wasted heartbeats | heartbeats in chains ending `no_progress` or `k_max` without a wake within ttl | < 20% |
| Single-request rate | heartbeat turns with one model request / all | > 95% |
| Net saving | avoided writes x (w - r) x C minus heartbeat reads x r x C, weights labelled estimates | positive per week |
| Learned ttl | longest warm / shortest cold gap per account | stable; alert when it drops below 50 min |

**Control arm.** Through the existing experiment framework, 10% of eligible
planner chains run with heartbeats disabled (shadow-recorded only), so the
cold wake rate without heartbeats is measured rather than assumed. The arm is
removed once two consecutive weekly reports agree.

**Recurring check.** A Matrix-owned skill `cache-heartbeat-audit` reads
`cache.heartbeat_report` and the events, computes the table above for the
last 7 days, lists anomalies (missed heartbeats with reasons, extra-request
heartbeats, wasted chains, learned-ttl drops) and recommends parameter
changes (`margin`, `k_max`, enablement per Provider). It runs weekly as a
Matrix Automation once Automations are available, and until then the planner
runs it on request; its runs use a cheap analysis preset, never the planner.
A breach of any target is reported to the owner with the evidence; the
service can auto-disable heartbeats for an account whose net saving is
negative two weeks in a row.

## 7. Shadow mode for other Providers

For Codex and Antigravity, cache refresh-on-read and the effective lifetime
are not proven. Matrix computes when a heartbeat would have been sent and
records whether the next real wake was warm, without sending anything. A
Provider is enabled only after shadow data shows wakes after `ttl` go cold
and a controlled experiment shows a heartbeat keeps them warm.

## 8. Edge cases

- A notice or reminder becomes ready while a heartbeat is queued: the
  heartbeat is withdrawn by its exact id before dispatch if still queued; if
  already running, the notice follows normally (both are cheap reads).
- The owner types while a heartbeat runs: normal queue behaviour; the
  heartbeat turn is tiny.
- Controller restart: chains are recomputed from persisted `TurnEnd` times
  and `peer_watches` rows; a heartbeat due during the outage is skipped if the
  worker restarted (3.1).
- The planner answers with more than `ok` because something needs action:
  that is allowed; it is the supervision use of the heartbeat.
- Midnight date change: see 3.1; no heartbeat is sent across a predicted
  prefix change.

## 9. Implementation outline

- New module `components/server-runtime/src/server/session_heartbeat.rs`:
  scheduler task (30 s), eligibility, timing, value gate, digest, submit via
  `Hub::submit_automatic` with origin `heartbeat`, withdrawal on notice.
- Inputs: peer watch registry and `peer_watches` rows (watches), Hub session
  state, persisted last `TurnEnd` time and worker epoch/generation, context
  usage, `recommended_idle_minutes`.
- Classification hook on committed `TurnEnd` of a heartbeat turn using the
  turn-level cache accounting already written for `cache_metrics`.
- Reclaim protection flag read by `session_reclaim.rs`.
- Service config schema and session override; Web: collapsed heartbeat turn
  rendering, cache panel counters.
- Tests: timing and margin adaptation; every eligibility rule; date-change and
  worker-epoch skips; chain stop rules and `k_max`; withdrawal when a notice
  arrives; restart recomputation; classification thresholds; reclaim
  protection; no heartbeat for non-enabled Providers (shadow records only).
- Live acceptance on Workshop/Studio: a Claude planner (>=300k context) watching an
  executor that runs >= 2.5 hours receives 2-3 heartbeats, each classified
  warm with a single request, and the final completion wake is warm; a
  control planner without heartbeats shows a missed wake for the same idle
  gap.

## 10. Companion: wait on spawn (subagent-like short delegations)

Short delegated tasks should cost the planner one tool call, like a native
subagent: dispatch and receive the result in the same call when it finishes
quickly, and fall back to the notice otherwise.

- `sessions.create` (with `notify:true` and an `initial_prompt`) and
  `queue.submit` (with `notify:true`) accept `wait_ms_before_async`, following
  the existing `workflows.start` option of the same name.
- The action holds the call until the watched turn settles or the wait ends.
  If it settles in time, the receipt carries the result the notice would have
  carried (outcome, stop reason, the last 1,200 characters of the reply, read
  hint) and the notice is not sent: the watch is settled as delivered in-call,
  so the planner is never woken twice for one result. Otherwise the receipt
  is the ordinary accepted receipt with `waited_ms`, the watch continues and
  the notice follows as today.
- The wait is clamped below the calling Provider's MCP tool timeout, minus 15
  seconds of safety: Codex declares `tool_timeout_sec=75` (wait <= 60 s).
  Claude Code's limit is measured with a probe during implementation and
  declared by the Provider (until then 60 s). A Provider that declares no
  limit gets no in-call wait.
- A turn of the planner that is held in a wait keeps its prompt cache warm,
  so no heartbeat is needed during it; heartbeats (section 3) resume only
  after the planner's turn ends.
- Reminders raised during an in-call wait are returned in the receipt instead
  of queued.
- Tests: settle inside the window (one result, no notice), settle after it
  (receipt then notice), cancellation of the caller's turn during the wait
  (watch continues, notice follows), clamp per Provider, restart during the
  wait (the persisted watch recovers and notifies).
- The `dispatch-plan` skill uses it for tasks the plan marks as short.

## 11. Revision 3: phasing after the revision 2 design review

The review (Codex sol-6-2-max, 10 high, 2 medium) established that an
ordinary Matrix prompt cannot satisfy constraint 2 or 3: the planner keeps its
normal permissions, so a heartbeat can run tools, consume a pending notice
(`calls.result`), trigger native compaction, retry, or take several requests.
Prefix reuse also depends on more than worker identity (model/effort changes,
tool and MCP changes, rendered date, compaction, per-turn injections such as
Matrix recall). Sections 3-5 therefore describe phase B only. Nothing sends a
heartbeat until every gate below holds for a Provider and account.

### Phase A (ships now)

1. **Wait on spawn** (section 10), independent of heartbeats.
2. **Attempt-level evidence.** For Claude, correlate each native request
   (`api_request` logs: start time, cache creation split into 5-minute and
   1-hour tokens, cache read, input, output; `docs/wait-cache-observability.md`)
   with its turn, session, account and native conversation. Record per
   request: start time, read, write split by retention, new suffix tokens.
   For other Providers record what they report and mark retention unknown.
3. **Effective TTL per account and route.** From attempt evidence: the
   retention actually used for the conversation breakpoint (1 hour vs 5
   minutes vs uncached), measured from request start, the longest warm and
   shortest cold gap. Unknown stays unknown.
4. **Wake classification.** For every wake of a planner (owner, notice,
   reminder, call notice), classify the first request: warm (positive read
   covering the prior prefix), cold (rewrite), or ambiguous; record the gap
   from the previous request start, context size, whether delegated work was
   progressing, and the invalidation causes visible to Matrix (worker epoch,
   generation, model/effort or tool changes, compaction, date).
5. **Shadow heartbeat accounting.** Compute, without sending, when phase B
   would have refreshed and what it would have cost and saved for each wait
   episode, using the measured retention and the real wake time. Persist
   with the events of section 6 (`shadow:true`).
6. **Recurring audit.** `cache-heartbeat-audit` (section 6) reports cold-wake
   rate, shadow net saving per account and Provider, effective TTL and
   invalidation causes weekly.
7. **Adapter feasibility spike (Claude).** With disposable fixtures and a
   scripted model API, determine whether the Claude runtime can issue a
   Matrix-owned refresh that is exactly one provider attempt, with no tool
   execution, hooks, retries, compaction or transcript mutation, on the
   native conversation's current prefix, and report the rendered-prefix
   comparison it can perform. Outcome: a documented yes with the mechanism,
   or no with what would be required.

### Gates for phase B (per Provider and account)

- The spike proves an enforced single-attempt refresh (no ordinary prompt).
- Measured retention for the conversation breakpoint is known and long
  enough that `0 < margin < ttl` with the timing budget below.
- Shadow accounting over at least two weeks shows positive net saving and the
  cold-wake rate it would remove is material (> 10% of eligible wakes).

### Phase B corrections (apply when enabled)

- Schedule from the start time of the latest confirmed request that read or
  wrote the shared prefix; carry a hard expiry and the worker/conversation
  binding to the native send; budget for scheduler polling, preflight,
  transport and clock error; drop attempts that cannot reach the provider
  before expiry; never retry.
- Before each send, compare conservative expected saving (probability of a
  compatible wake within the refreshed window, from measured progress, times
  the avoided rewrite) with the full cost of the refreshes still needed;
  `k_max` remains a hard spend cap above that.
- Persist attempt reservations, charges and stop reasons against the session
  incarnation and wait episode before handoff; charge uncertain attempts
  without replaying; cap total autonomous refresh spend per wait episode
  across reminders and restarts until verified owner activity.
- Enrol only through reconciled watches with both incarnations, ownership
  and visibility checked; reserve the refresh identity at every ingress; the
  refresh is not a queue prompt, so real notices, reminders and owner sends
  always take priority and invalidate an unstarted refresh.
- Progress means observed activity, not `Running`; blocked states (approval,
  question) stop the chain; delegated calls (`calls.start`, `review.start`)
  count as wakes too.
- Protection from reclaim is a bounded, expiring lease checked by both the
  reclaim and idle-hibernation paths; it yields to foreground capacity and
  critical memory pressure.
- Classification requires positive read coverage of the expected shared
  prefix, uses correlated attempt records, and stops paid sends on missing or
  ambiguous evidence.

### Phase A implementation evidence

The Controller retains `request_observed`, `wake_classified`, `shadow_chain`
and `ttl_observation` for 30 days on both stores. The turn and notice hooks
queue telemetry only. Completion and reminder handoffs preserve the
delegation evidence available before the watch retires. Claude attempt events
reuse the worker's existing OTLP projection. Aggregate-only turns and gaps in
the attempt feed remain unknown for first-request classification and retention.

Wake classification uses the prior request's cacheable prefix and the first
correlated request's read and write counts. Partial coverage is ambiguous.
Shadow estimates run after the real wake and use observed progress near each
scheduled time, with a two-minute activity threshold for running targets and
30-second sampling. Missing due-time progress leaves the chain estimate
unknown. The accounting uses section 2a's base-input token equivalents for
the cache read and avoided cache rewrite. It excludes new input and output
overhead and is an estimate of the measured wait episode. Reported retention
bounds exclude pairs with a known invalidation. The launch signature and
worker-local date are partial signals for rendered-prefix changes.

#### Spike result

**No verified equivalent-prefix single-attempt refresh.** The disposable
Claude Code 2.1.333 CLI fixture used a scripted loopback Messages API and
tested a resumed print with session persistence off, built-in tools disabled,
all hooks disabled, auto-compaction disabled and maximum retries set to zero.
The successful resume made one Messages attempt, retained the original user
message, left transcript hashes unchanged and skipped the planted prompt
hook. The overload test made one attempt and exited with an error.

The two rendered system arrays matched in this fixture. The baseline had 25
tool definitions and the restricted candidate had zero, so the requests had
different cache prefixes. A second resume preserved both arrays and enforced
a one-turn limit. Its first response executed the fixture Bash tool before
Claude stopped, even though only one Messages attempt occurred. The fixture
compared actual Messages bodies. The
runtime's structural launch signature cannot substitute for that comparison.
Phase B requires a native, content-preserving preflight or Provider-supported
refresh primitive with access to the complete rendered cache prefix and a
hard single-attempt transport with tool, hook, compaction and transcript side
effects disabled.

The stdio MCP tool completed after 76.03 seconds on the default path. With
`MCP_TOOL_TIMEOUT=2000`, the same tool timed out after 2.02 seconds. This
establishes a default lower bound of 76 seconds for the pinned native CLI.
The exact default ceiling was unmeasured.

Reproduce with `nix develop -c python3 tools/planner_heartbeat_probe.py
--claude /absolute/path/to/the/pinned/claude`.
