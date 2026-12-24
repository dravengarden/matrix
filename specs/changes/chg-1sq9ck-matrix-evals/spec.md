# Matrix Evals: continuous evaluation, experiments and reports

## Context

### Goal

Matrix runs agents across Providers (Claude Code, Codex, Antigravity,
Matrix Pi, DeepSeek variants), accounts, presets and its own surfaces (Matrix
MCP, Zion memory, built-in skills, delegation, review, managed calls, cache
policy, capability exposure). Every one of these is a *policy* that can be
better or worse, and today we change them on intuition plus ad-hoc scripts.

Matrix Evals is the subsystem that lets an agent (primary consumer) and the
owner (secondary consumer, assumed to be a frontier-level data scientist)
continuously answer, with defensible statistics:

1. **Monitoring** — what is the current state of every policy, what regressed,
   when, and after which release or configuration change.
2. **Causal comparison** — is variant B better than A on the outcome we care
   about, within guardrails, at a stated confidence and power.
3. **Offline evaluation** — on a fixed, replayable task set, how reliable is a
   configuration (pass@k / pass^k), at what cost, within an explicit token
   and money budget that an agent may spend on its own.
4. **Reporting** — immutable, reproducible analyses (experiment readouts,
   periodic digests, investigations) that bind every number to a frozen
   query result.

The subsystem must stay extensible: new fact families, metrics, scorers,
experiment layers and report types are added by declaration, and metrics that
prove useless are deprecated and retired without schema surgery.

Audience rule: use industry-standard metric definitions and statistical
vocabulary (OEC, pass^k, CUPED, confidence sequences, MDE, SRM, CATE, FDR,
Cohen's κ, recall@k, etc.); do not simplify for novices.

### Real cases that motivate it (Workshop, 2026-11..12)

- Matrix MCP: 7-day dedup audit of 4,991 calls had `cowboy_read` 8.9% and
  `cowboy_execute` 17.6% error rates, `review.start` 32.6%, `widgets.publish`
  38.5%, 61% same-session repeated `help`, 29.6% `calls.result` pagination.
  `aa-validation-v1` (254 sessions) still showed 6.8–11.1% errors and
  p95 latency 3.8–50 s.
- Zion memory: 4-tool `direct_v1` cut errors 3.02% → 1.76%, but 67% of
  sessions never call memory; recall *usefulness* is unmeasured.
- Post-edit diagnostics: 4,748 pushes in 7 days, 95.5% `nothing_to_deliver`,
  1.9% injected.
- Cache: Claude Code warm-share 98.8% (<5 m) → 88.8% (60–120 m); Antigravity
  94.4% warm, 75.7% at 2–6 h; Codex >6 h 71.6%; 85% of Codex uncached tokens
  from single-turn managed calls; Antigravity first-request attribution
  `ambiguous` in 606/606 heartbeat turns; DeepSeek keep-alive lost money.
- Review routing: `gpt-6.2-astra:max` median 6.42 M tokens, 19 min, 10.2
  findings, approve 1.6%; Opus High median 2.42 M tokens, 5 min, 2.3
  findings. Which reviewer's findings are *correct and acted on* is unknown.
- Delegation: 546 `delegation.finished` in 7 days, 9.9–24.8 M tokens per
  delegated Sol task; refusals and `structured_output_invalid` void whole
  turns.
- Execution: 145 `unattended_reaped`, 38 `disconnected`, 18 `backpressure`
  per week; tool overhead only in scattered logs.
- Matrix Pi (0.3.x) is a new harness running the same models as Codex/Claude
  presets — a natural same-model/different-harness comparison with no
  measurement path.
- Accounts: plan-window quota that expires unused is invisible waste; USD
  cost exists only as `estimated_api_equiv_microusd` in Clio logs and in
  `provider_usage_events` (DeepSeek only).

### Existing substrate (code at `4d19f5fba`)

| Area | What exists | Gap |
| --- | --- | --- |
| Perf / Observability | `/matrix:perf` (`src/cowboy_skills_catalog/perf/`), `diagnostics.observability_overview` (`src/observability_overview.rs`), Analytical Query Contract (`src/analytical_query.rs`), read-only dashboard `web/src/observability/` | Front-end/runtime only; no agent-behaviour metrics |
| Experiments | `decision_rule_insitu_v1` (`components/store/src/store/experiments/`), session-incarnation SHA-256 bucketing, SRM, 2,000-resample cluster bootstrap, Clopper-Pearson, pre-registration, guardrail watcher, proposal governance, `web/src/ExperimentsPanel.tsx` | `prompt`, `cache_policy`, `mcp_plugin` layers typed but not dispatched; only session unit; no CUPED, no implemented `sequential_av`, no power/MDE, no HTE, no FDR |
| MCP facts | `cowboy.mcp.call` Clio signal for every call; `experiment_mcp_call_facts` | Durable rows only for experiment-assigned sessions; `skills.load` folds into `other` |
| Turn / cache | `turn_cache_facts`, `session_cache_events`, `cache.heartbeat_report`, `accounts.cache_metrics` | Per-session/account reads only; no cross-Provider rollups; attribution gaps |
| Tools | Raw `events` transcript | No structured tool-call projection |
| Delegation / review | `managed_agent_calls`, `route_receipts`, Clio `delegation.*`, `review.*`, `call.*` | No outcome-quality label per route (stated in `chg-tn61bc`) |
| Memory | MCP call facts for `memory_*` | No recall-use or injection-value signal |
| Cost / accounts | `src/usage.rs` file-cached snapshots, Clio cost estimate | No durable cost or quota-window fact |
| Offline evals | `model-intel` (methodology, pilots with blind adjudication, `field.ts`), `tools/*_native_baseline.json` | No generic runner, task suite, trial isolation or budget ledger |

| Telemetry lanes | Claude Code request evidence streams Machine → Controller (`src/remote_runtime/cache_events.rs`); Clio diagnostic store keeps 7 days / 128 MiB (`req-v10002`) | Codex/Antigravity request evidence stays in Machine-local Clio; Antigravity has turn-level diagnostics only; Matrix Pi and DeepSeek variants have no request observer (`src/worker/request_observation.rs`) |

### Constraints

- **Zero agent impact by default** (owner hard rule): collection,
  projection, scoring and analysis run off the agent hot path and add no
  prompt tokens and no resident MCP tools. Evals is optional
  (`[evals] mode`, default `off`); the only agent-visible addition, when
  enabled, is one bounded built-in skill descriptor (`/matrix:evals`, same
  mechanism as `/matrix:perf`). Today's durable MCP fact write is awaited inside the MCP
  handler (`experiments_runtime.rs:168`, `actions.rs:781`,
  `memory_relay.rs:322`); E0 moves it to an asynchronous batcher before
  widening it to every session.
- **Privacy**: facts use closed vocabularies; no prompt, document, code or
  tool-argument content is stored in facts. Content-reading scorers (judge,
  optional feedback classifier, failure clustering) run only under the evals
  budget, through an owner-approved provider boundary, after secret
  redaction, with per-workspace opt-out, and store only scores,
  closed-vocabulary facets and evidence pointers (`session_id`, `seq`).
  Nothing derived from transcripts enters Git without redaction and owner
  approval.
- **Clio stays diagnostic** (`req-v10001`/`req-v10002`: 7-day, bounded,
  "must not become the accounting store"). Evals never backfill from Clio
  storage; live signals are captured at emission into the fact ledger.
- **Vela is the store that Evals reads** (`req-evefk7`, decision of the owner,
  2026-12-23). The Controller sends each content-free fact to a Vela collector
  on the same host and computes every metric there, from facts. The ledger is
  the send queue. This replaces the local rollups and the earlier rule that
  nothing reads the copy.
- Both store backends (PostgreSQL and SQLite) are first-class
  (`specs/domains/durable-store.md`); SQLite's single writer lock is a
  binding constraint.
- Session agents (`chg-y04py9`, S1 shipped in `migrations/0126_session_agents.sql`)
  change the Provider/account behind a session in place; attribution uses
  `(session_id, session_created_at_ms, agent_no)`.
- Interactive turns have priority over eval workloads on shared accounts.

## Options & Trade-offs

### Platform

| Option | Summary | Verdict |
| --- | --- | --- |
| A. Extend per-feature | Keep adding bespoke tables, MCP reads and panels per concern | Rejected: today's fragmentation (6 sources, 5 query styles) is the problem |
| B. External platform | GrowthBook / Statsig / Eppo for experiments, Langfuse / Phoenix for traces and scores | Rejected as the system of record: assignment must happen inside the session-creation transaction with fork inheritance, ineligibility, fencing and safety halt; units we need (switchback, workspace/account clusters, call-level paired review) are not expressible; governance treats an agent as experiment operator (`draft_and_pause`, `self_promotion_denied`); a second UI and service for a single owner; data egress |
| C. Built-in layered evals platform | One fact ledger, one score model, a declarative metric registry, one analysis engine shared by monitoring, experiments, offline evals and reports | **Chosen** |

Within C, reference implementations are **test oracles**, not dependencies,
chosen per estimator: GrowthBook `gbstats` (delta method, CUPED,
fixed-horizon and its sequential test, Bayesian), `clubSandwich`/`sandwich`
(CR2 small-sample cluster-robust errors), the `confseq` package
(asymptotic confidence sequences), R `survival`/`cmprsk` (Aalen-Johansen,
RMST), `ruptures` (PELT), and `scipy.stats` (exact tests). Inspect AI's
task/sample/epoch/scorer model shapes the offline runner; OTel GenAI
semantic conventions (pinned version) name fact attributes so an exporter
to Langfuse/Phoenix/DuckDB is a leaf addition.

### Storage

| Option | Verdict |
| --- | --- |
| Main operational database, unpartitioned `eval_facts` indexed by `(family, observed_at_ms)` with chunked pruning | **Chosen for PostgreSQL**: ~10⁵–10⁶ rows/day fits; no runtime DDL, `store::copy` stays a static table list |
| PostgreSQL declarative partitions by (family, day) | Rejected: ~1,440 child tables break `store::copy`'s static `BASE TABLE` contract (`copy.rs:321-334`), force partition keys into every unique constraint and need runtime DDL outside `sqlx::migrate!` |
| SQLite facts in the operational store file | Rejected: high-volume inserts, backfills and pruning would contend with the operational writer lock (`req-v8rdhq`, `req-y10001`) |
| **Separate SQLite file `evals.sqlite`** for `eval_facts` and projector state, with its own WAL and writer; scores, reports, budgets, findings and assignments stay in the operational store | **Chosen for SQLite** |
| Embedded columnar (DuckDB/Parquet) as system of record | Rejected as a part of Matrix. Since 2026-12-23 the reads use Vela, a columnar store beside Matrix (`req-evefk7`) |
| Clio log store as fact source | Rejected (diagnostic, 7-day bounded) |

### Outcome labels

| Option | Verdict |
| --- | --- |
| Tokens/latency/errors only | Rejected: compares cost, not quality |
| LLM judge on every session | Rejected: cost, egress and uncalibrated bias |
| Layered: deterministic signals and deterministic implicit feedback for all episodes, budgeted calibrated judge on a stratified sample, explicit owner labels as gold | **Chosen** |

### GUI placement

| Option | Verdict |
| --- | --- |
| Fold Experiments (including approvals, Pause, Safety Fence) into a read-only Evals workspace | Rejected: removes the owner's governance and emergency-stop controls (`ExperimentsDetailView.tsx:33-59,302-321`) or duplicates them |
| **Read-only Evals analytical workspace + existing governance control plane** (Settings → Experiments for proposal approve/reject, Pause, Safety Fence; extended to eval-run approvals and owner labeling) with deep links both ways | **Chosen** |

### Optionality and extension boundary

| Option | Verdict |
| --- | --- |
| Everything in Core, always on | Rejected: violates the default-zero-impact rule and makes every opinionated metric, scorer and suite a Core release concern |
| Everything as plugins, including the ledger and experiment kernel | Rejected: experiment assignment and exposure must stay transactional in Core; budget, gold-label and governance enforcement cannot be delegated to plugins; disabling a plugin must never break experiments |
| **Core kernel + optional modes + plugin extensions**: Core owns mechanisms that need transactional correctness, safety or shared contracts; metric packs, content scorers, suites/harnesses, exporters and domain views are plugins on the existing plugin lifecycle | **Chosen** |

## Decision & Invariants

### Optionality and extension boundary

**Modes.** `[evals] mode = off | monitor | full` in operator configuration
(default `off`):

- `off` — behaviour equals today: only facts required by running
  experiments are captured, for assigned sessions only; no projectors,
  `evals.*` actions beyond `evals.health`, GUI workspace or
  `/matrix:evals` descriptor.
- `monitor` — all Core fact families, `evals.*` reads, the
  read-only workspace and the `/matrix:evals` descriptor.
- `full` — adds labels, the budget ledger, reports, findings and plugin
  extensions (scorers, suites, metric packs).

Switching modes is reversible: lowering a mode stops capture and hides
surfaces without deleting facts, which expire by retention.

**Stability contract.** Core holds mechanisms and contracts only — never
policies, heuristics or concrete metrics. The test is expected change
frequency: anything we expect to tune more often than a Core interface
should change (heuristics, thresholds, taxonomies, metric definitions,
rubrics, suites) lives in a versioned plugin. Core interfaces (fact
envelope, family registration, deriver/scorer/metric-pack/suite contracts,
layer and dispatch-hook contract, score model, snapshot schema, `evals.*`
protocol) are versioned and evolve additively; a breaking change requires
its own architecture change. Core churn is itself tracked (Core interface
revisions per quarter) in Data health.

**Core kernel** (Matrix Core; present in every build, inert when `off`):

| Kernel | Why Core |
| --- | --- |
| Fact ledger: envelope, family registration API, capture channel, Machine telemetry frame, projector runtime, retention, lane health | Hot-path isolation and a shared contract |
| Raw Core fact families — direct projections of data Core owns, no interpretation: `turn`, `llm_request`, `tool_call`, `user_turn` (interrupt flag, latency, length bucket, normalized content hash), `mcp_call`, `skill_load`, `delegation`, `review_finding` (severity, location; no disposition), `cache_event`, `execution_event`, `account_window`, `prompt_footprint` (bytes per declared component id), `cost` (pricing code; prices are a data file), `release_marker`, `lane_health` | Data Core already owns; experiments depend on them |
| Experiment kernel: assignment, units, exposure, governance, SRM, safety fence, and a fixed set of dispatch hook points (session-creation configuration, MCP surface selection, prompt assembly, cache policy, routing resolution, capability policy, memory injection) | Transactional correctness and governance; layers and parameters are declared, not enumerated in Core |
| Score model and label authority (`owner_label` only from human endpoints; calibration gate applied to every scorer regardless of origin) | Trust boundary |
| Budget ledger, eval account pool, interactive-headroom fence | Spend safety |
| Analysis engine (`components/evals-stats`) and oracle gate | Decision integrity |
| Metric registry schema, report and snapshot store, publish lint, `evals.*` protocol, governance plane, generic GUI sections | Shared contracts and surfaces |
| Deriver and scorer runtimes (scheduling, watermarks, versioned re-derivation and re-scoring, budget and lease enforcement) | Execution and trust boundary; the logic they run is plugin code |

**Plugin extensions** (existing plugin lifecycle: immutable releases,
generation digests, activation authority, Machine membership):

| Extension | Kind | Contract |
| --- | --- | --- |
| Metric packs (cache, memory, review, delegation, Provider-harness comparisons, …) | new `eval_metric_pack` (declarative) | Metric declarations, default strata, optional web slot views; metrics are namespaced `<plugin>/<metric>`; deactivating a pack hides its metrics and keeps facts |
| Derived fact families: `task_episode` segmentation and `task_class`, repeat-request detection, prompt-component taxonomy refinements, and any future interpretation of raw facts | new `eval_deriver` | Deterministic and content-free (reads facts only), versioned, namespaced output families, re-derivable over retained raw facts; a new version writes alongside the old until consumers migrate |
| Deterministic scorers: delivery-closure checklist, commit landed / reverted within maturity window, review-finding disposition, delegation adoption, implicit-feedback rules | new `eval_scorer` with `content_access: none` | Versioned; no lease or budget needed; same calibration gate as every scorer before entering an OEC |
| Experiment layers and parameters (skills, memory, routing, capability, Provider harness, cache policy, MCP surfaces, …) | declared by the owning plugin or Core component | Layer = name + parameters (typed, default, range) + bound hook point + declared shared resources; a new layer needs no Core change unless it needs a new hook point |
| Fact producers for plugin-owned domains | existing kinds extended | `agent_provider` plugins declare request observers and per-Provider coverage (Matrix Pi ACP request log, Antigravity); `memory_backend` (Zion) emits `memory_op`; `code_intelligence` emits `post_edit`; facts go through the Core capture channel and family schemas |
| Content scorers: judges, implicit-feedback classifiers, failure clustering | new `eval_scorer` with `content_access: leased` | Runs only under a Core budget reservation, reads transcripts through a Core-issued, redacted, time-bounded read lease on the eval account pool, returns closed-vocabulary scores and facets; cannot write `owner_label` or decisions |
| Offline suites and harness adapters (Matrix-native suites, Terminal-Bench via Harbor, seeded-defect review suites) | new `eval_suite` | Task schema, graders, harness launcher bound to `eval_trial` sessions; trials fenced and budgeted by Core |
| Exporters (OTLP, Langfuse, DuckDB/Parquet) | existing `telemetry_backend` | Read-only export of facts and scores |
| Domain views | existing core-web plugin host slots | Rendered from snapshots; read-only |

First-party packs, scorers and suites ship as first-party plugins built in
this repository. Snapshots and reports record each contributing plugin's
`id@version` and generation digest. Plugin-provided estimators are not
admitted; only the Core engine produces decision-grade statistics.

**Version pinning.** An experiment's pre-registration pins the versions of
every metric pack, deriver and scorer its primary and guardrail metrics
depend on. Upgrading or deactivating a pinned plugin while the experiment
runs is refused (or requires pausing it); if a pinned plugin becomes
unavailable, the decision is `inconclusive`, never silently recomputed.
Disabling any Evals plugin never changes assignment, exposure or agent
turns.

### Architecture (layers)

**L0 — Fact ledger.** An append-only `eval_facts` store of typed *fact
families*. Each family declares name, `schema_version`, grain, closed
dimension vocabulary, numeric measures, ingestion lane, per-Provider
coverage, retention tier and OTel mapping. Common envelope:
`fact_id, family, schema_version, observed_at_ms, owner_user_id, session_id,
session_created_at_ms, agent_no, session_origin (interactive | managed_child
| automation | eval_trial | system), eval_trial_id?, task_episode_id?,
turn_seq?, provider, provider_version, model, effort, account_id,
machine_id, execution_mode (native | remote | split), workspace_key,
release_set (controller, machine, web, plugin digests), config_digest
(resident prompt, MCP profile/surface, skills catalog, capability policy)`.
Experiment exposure is **not** embedded; analyses join the assignment
tables by unit key and time. Rows have no `ON DELETE CASCADE`; the facts
store participates in `Store::retained_session_ids()` and expires by
retention tier, not by session purge.

Three ingestion lanes, each with loss and coverage counters exposed as
facts of their own:

1. **Durable-source projectors** (backfillable as far as the source
   retains): `events` (turn ends, tool calls, user turns), `turn_cache_facts`,
   `session_cache_events`, `session_agents`/segments, `managed_agent_calls`,
   `route_receipts`, `runtime_incidents`, `provider_usage_events`,
   `experiment_mcp_call_facts`. Idempotent, resumable from per-family
   watermarks (`eval_projector_state`).
2. **Controller live capture**: Controller-side signals (MCP calls, memory
   relay, delegation/review/call lifecycle, cache decisions, rollover,
   capability refusals, post-edit pushes) are copied at emission into a
   bounded asynchronous channel drained by a batcher; on overflow facts are
   dropped and counted, never blocking the emitter.
3. **Machine telemetry frames**: a protocol-gated
   (`MACHINE_PROTOCOL_VERSION` > 74, full Machine release) batched frame
   generalizing `src/remote_runtime/cache_events.rs` streams per-request
   usage, execution events and post-edit observations for every Provider.
   Request observers are added for Matrix Pi (ACP request log) and DeepSeek
   variants; Antigravity declares turn-level `llm_request` granularity
   until it exposes request usage. Older Machines simply report lower
   coverage.

Initial families:

| Family | Grain | Lane / source |
| --- | --- | --- |
| `turn` | turn | 1: `events` turn ends + `turn_cache_facts` |
| `llm_request` | provider request (turn for Antigravity) | 3 (Claude Code already via 2-equivalent stream) |
| `tool_call` | native or Matrix tool invocation | 1: `events` (name class, status, error class, duration, response bytes, retry-of) |
| `user_turn` | user message | 1: `events` (interrupt, latency since agent turn end, length bucket, repeat hash match) |
| `task_episode` | user request → closure | derived by the first-party `eval_deriver` over `user_turn`/`turn` (episode boundaries, `task_class`) |
| `mcp_call` | Matrix / Zion MCP call | 2, every session |
| `skill_load` | skill load / read | 2 (adds `skills.load` to the inner-op vocabulary) |
| `memory_op` | recall, injection, put, forget | 2, registered by the `memory_backend` plugin contract (memory ids, hit counts, bytes, tokens) |
| `delegation` | managed call / delegated session / review | 1 + 2 (route, preset, tokens, wall time, outcome, refusal class, findings count) |
| `review_finding` | finding | 1: review result documents (severity, location); disposition is a scorer output |
| `cache_event` | wake, rollover, keep-warm, heartbeat | 1 + 2 |
| `execution_event` | disconnect, reap, backpressure, prompt loss, crash | 1 (`runtime_incidents`) + 2 + 3 |
| `post_edit` | post-edit observation/push | 2 + 3, registered by the `code_intelligence` plugin contract |
| `account_window` | account × plan window | new durable snapshot history in `src/usage.rs` (each refresh appends; window reset closes a row with expired quota) |
| `cost` | request or turn | derived: `llm_request` × versioned price table (`models/prices.toml`) → API-equivalent USD; plus plan-quota consumption |
| `prompt_footprint` | session start / config change | E0: Matrix-owned components (MCP schemas, skills index, memory injection, Matrix guidance); native prompt and AGENTS.md/CLAUDE.md sizing gated on a later Machine adapter extension |
| `release_marker` | deploy / config change | 1: component deployments, skill/prompt digest changes, experiment transitions |
| `lane_health` | lane × window | all lanes: emitted, dropped, lag |

Projector or batcher failures record registered signals and never block a
turn. Vela keeps facts for 365 days. The ledger keeps them for 14 days
(configurable) and until they are sent. Suite trials and report snapshots are
kept until retired.

**L1 — Labels and scores.** One polymorphic `eval_scores` table attachable
to `fact`, `turn`, `task_episode`, `session`, `trial`, `delegation` or
`review_finding`. Each score has `scorer_id@version`, `source`
(`deterministic | implicit | judge | agent_annotation | owner_label`), value
type (boolean / [0,1] / categorical / ordinal), confidence, cost, maturity
(`provisional` until its observation window closes, then `final`) and
evidence pointers. Scorers are versioned; a new version may re-score history
within budget. Initial scorers:

- *Deterministic outcome* (first-party `eval_scorer` plugins with
  `content_access: none`; per `task_episode`, applicability declared per
  `task_class`; inapplicable episodes are `not_applicable`, never failures):
  verify gate run and passed, commit landed, commit not reverted within a
  declared maturity window, push/deploy receipt, delegation result adopted
  by the parent, review finding later fixed (a later diff touches the cited
  location) or dismissed, and a Matrix-defined delivery-closure checklist
  (pushed when required, gate run, verification before completion claim,
  worktree clean) declared in the registry.
- *Implicit feedback* (deterministic rules in a first-party `eval_scorer`
  plugin by default): interrupt, time-to-next
  user turn, repeat-request (normalized-hash match against prior user turns
  in the episode), redo after revert. An optional small-model classifier
  (an `eval_scorer` plugin; `correction`, `redo_request`, `approval`, …)
  runs only under the evals budget and the content-scorer boundary. Both are calibrated against owner
  labels (agreement and confusion matrix reported) before entering an OEC.
- *Judge* (provided by an `eval_scorer` plugin): rubric-scored by a
  configured model on a stratified sample under the evals budget; blinded to Provider, harness and model identity
  (stripped transcript metadata); per-Provider bias residuals tracked
  against owner labels; admitted to primary metrics only when Cohen's κ
  (binary) or Krippendorff's α (ordinal) against owner labels has a 95% CI
  lower bound above its declared floor on at least 100 labels.
- *Owner labels* (`owner_label`, the only gold source): written only by
  authenticated human endpoints (CLI with owner auth, governance UI).
  Agent-MCP annotations are stored as `agent_annotation`, never used as gold
  or for calibration.

**L2 — Metric registry (definitions as code).** Metrics are declared in a
versioned registry (`evals/registry/*.ts`, compiled into a generated Rust
table checked by `just evals-registry-check`). Each declaration has `id`,
version, domain, role (`oec | driver | guardrail | diagnostic`), statistic
(proportion, ratio of sums, mean, quantile, rate per exposure,
time-to-event with competing risks), numerator/denominator over fact
families and scores, analysis unit, applicability (task classes,
providers), maturity window, direction, default strata, minimum n,
pre-period covariate, guardrail thresholds, owner and lifecycle
(`incubating → active → deprecated → retired`). GUI, MCP reads, experiment
scorecards and reports derive from the registry. Retiring a metric is a
lifecycle change; facts stay. Changing a definition creates a new metric
version; experiment parity checks compare versions explicitly.

Metric meta-evaluation is reported per metric: sensitivity (share of past
experiments where it moved significantly), directional agreement with the
OEC, variance and MDE at current traffic, label coverage and consumers.
Metrics without consumers or sensitivity over a configurable horizon are
proposed for deprecation in the digest.

**L3 — Analysis engine.** One leaf crate (`components/evals-stats`, no
dependency on store or server crates) used by monitoring, experiments,
offline evals and reports; the existing
`components/store/src/store/experiments/stats.rs` routines move into it.

- *Units and clustering*: the independence unit is the randomization unit
  (default session incarnation `(session_id, session_created_at_ms)`;
  `agent_no` is a dimension, not an independent cluster). Estimates are
  cluster-robust at that unit.
- *Design-matched inference*:
  - session units: delta method for ratio metrics (linearized), cluster
    bootstrap as cross-check;
  - few clusters (workspace, account; G < 30): CR2 small-sample
    cluster-robust errors with Satterthwaite df, or randomization
    inference;
  - switchback: randomization inference over the slot assignment with
    pre-declared washout (carryover-robust design after Bojinov,
    Simchi-Levi and Zhao), plus a carryover diagnostic comparing
    post-switch to steady-state slots;
  - paired calls: paired differences (continuous) and McNemar / exact
    binomial (binary), with randomized presentation order to adjudicators.
- *Multi-arm*: (k−1)-df SRM (overall and per stratum/cell); Dunnett-type or
  Holm FWER control across treatment arms on primary metrics and planned
  cells; Benjamini-Hochberg FDR across secondary metrics. Every arm is
  analyzed (no `primary_treatment_arm` truncation).
- *Variance reduction*: CUPED/CUPAC with covariates frozen before
  assignment (unit's pre-period window ending at experiment start, or
  creation-time exogenous features); ratio metrics use linearized CUPED;
  realized ρ² is reported. Covariates never include in-experiment outcomes.
- *Sequential*: fixed horizon, or always-valid asymptotic confidence
  sequences (Waudby-Smith et al.) on influence-linearized estimators with a
  declared burn-in; implements the existing `sequential_av` flag.
- *Outcomes with infrastructure failures*: the primary estimate is
  intention-to-treat (infra failures count as the outcome they produced); a
  validity gate tests infra-failure-rate imbalance between arms; an
  infra-clean conditional decomposition (excluded from numerator and
  denominator) is reported as secondary and labeled conditional.
- *Time-to-event*: competing-risks cumulative incidence (Aalen-Johansen)
  and RMST; abandonment and failure are competing events, not censoring.
- *Small cells*: empirical-Bayes shrinkage (beta-binomial / normal) for
  rankings across tools, error codes, skills and routes.
- *Heterogeneity*: pre-declared strata (Provider × model × task class ×
  execution mode × context bucket) with per-stratum effects and an
  interaction test; exploratory CATE is labeled exploratory.
- *Power*: MDE and expected duration at registration from historical
  variance; experiments that cannot reach power in their horizon are
  refused at proposal.
- *Observational*: interrupted time series and changepoints (PELT on daily
  series) around `release_marker`s; labeled `observational`; can only open
  findings or draft experiment proposals.
- *Oracle*: each estimator declares its reference implementation and
  tolerance; `just evals-stats-oracle` compares on shared vectors (extending
  `insitu_v1_vectors.json`). A standing A/A experiment reports the realized
  false-positive rate.

**L4 — Experimentation upgrade.** The experiment framework stays the system
of record and gains:

- *Parameter registry* (`experiment_parameters`): layers and their typed
  parameters (default, allowed range, shared resources) are declared by the
  owning plugin or Core component and bound to one of Core's fixed dispatch
  hook points; arms set parameter values. Adding a layer is a declaration;
  only a new hook point is a Core change.
  Existing typed overrides (`prompt`, `cache_policy`, `mcp_plugin`) are wired
  to dispatch; new layers `skills`, `memory`, `routing`, `capability`,
  `provider_harness` (e.g. Matrix Pi vs native CLI on the same model).
  Layer parsing becomes forward-compatible (unknown layers are read as
  `unknown` and ignored by older releases); the SQLite `CHECK (layer IN …)`
  constraint is removed by a data-preserving rebuild with fixtures
  (`req-6d2w4d`).
- *Units*: a new non-cascading `experiment_unit_assignments` table keyed by
  `(experiment_id, unit_kind, unit_key)` for `session`, `workspace`,
  `account`, `call` (paired) and `timeslot` (switchback). Session
  assignments keep their existing table and transaction; deleting a session
  never deletes assignment evidence used by SRM.
- *Holdouts*: long-running global holdouts per durable feature (memory
  injection, post-edit push, skills index) are **exclusion domains**: held-out
  units are removed from eligibility of experiments in the same layer, so a
  holdout coexists with one running experiment per (owner, layer).
- *Interference rules*: a layer declares the shared resources it touches
  (prompt-cache prefix, account quota, memory store); the registry rejects a
  unit that would leak treatment through a declared resource.
- *Bandits* (later): only for low-risk parameters, with a fixed randomized
  control share and logged propensities for IPW estimates.
- *Eval-trial pinning*: offline trials use a dedicated `eval_trial`
  assignment source carrying an arbitrary parameter configuration; trials
  are excluded from live randomization, SRM and production metrics by
  `session_origin = eval_trial`.
- *Governance*: unchanged (approved proposals, `read_only |
  draft_and_pause`, transitive `self_promotion_denied`,
  `fresh_session_widens`), extended to eval runs and reports below.

**L5 — Offline evals.**

- *Suite* (versioned in Git under `evals/suites/<id>/`): tasks with
  repository snapshot (repo + commit), prompt, environment requirements,
  graders (deterministic first, rubric judge second), task class,
  human-time estimate, split (`capability | regression | held_out`) and
  provenance. Tasks harvested from production are redacted and
  owner-approved before commit.
- *Run*: configuration under test × tasks × n epochs with **n > k** for any
  reported pass^k (default n = 2k); each trial is a fresh `eval_trial`
  session in an isolated worktree with no access to other trials. Trials
  are fenced: they cannot call `calls.start`, `sessions.delegate`,
  `review.start` or `evals.*`, unless the suite declares delegation as the
  behaviour under test, in which case descendant spend is charged to the
  run. Each trial has turn-count and wall-time watchdogs. Infra failures
  are retried and not counted as attempts; a task with fewer than k valid
  epochs is reported as incomplete, never estimated.
- *Results*: unbiased pass@k and pass^k per task, aggregated over tasks with
  task-level bootstrap CIs; paired comparisons across configurations on the
  same tasks; cost per success; tokens and wall-time distributions; per-task
  discrimination (saturated tasks flagged).
- Suites and harness adapters are `eval_suite` plugins; the Core runner owns
  trial sessions, isolation, fencing, budgets and statistics. External
  benchmarks (Terminal-Bench via Harbor) are optional suite plugins whose
  results feed `model-intel`.

**Budget ledger (shared by L1 judges, L5 runs and L6 clustering).**
`eval_budgets` define scopes (owner, root-session lineage, run) and rolling
windows (day, week) in tokens and API-equivalent USD.

- Every job reserves a pre-flight estimate under a durable `operation_id`
  (`req-g10003` pattern) before starting; reservations survive Controller
  restart and are released only after the job's workers are confirmed
  exited.
- Spend is metered per request where the Provider reports it and per turn
  otherwise; for turn-metered Providers the reservation includes a declared
  per-turn upper bound, and the turn watchdog stops a trial before the next
  turn when the remaining reservation cannot cover it.
- Auto-approve thresholds apply cumulatively across the root-session
  lineage and the owner's rolling window; above them a proposal needs owner
  approval in the governance plane.
- Eval jobs run only on accounts in an owner-declared eval pool, with
  per-account concurrency limits and a headroom fence that defers eval work
  when interactive quota is at risk; accounts whose plan-window quota would
  otherwise expire are preferred.

**L6 — Findings and trace mining.** A deterministic Controller background
job (not an LLM Automation) computes the daily digest: guardrail breaches,
changepoints aligned to release markers, drifts beyond control limits, SRM
alerts, experiments at decision boundaries, saturated suites, lane health,
metrics proposed for deprecation. Findings are durable rows with severity,
evidence query and exemplar sessions. Optional LLM work (digest narrative,
failure clustering: facet extraction → embedding clustering → cluster
description) is provided by `eval_scorer` plugins and runs under the budget and content-scorer boundary, with a
minimum cluster size, storing only facets and pointers; Automations gain an
`evals` read scope for these optional runs. Promoting a cluster to a suite
task requires redaction and owner approval.

**L7 — Surfaces.**

*Agent (primary).* Built-in `/matrix:evals` skill (immutable config,
bounded size, listed only when mode is `monitor` or `full`) routes: overview → drill-down → classify (defect fix /
experiment proposal / routing refresh via `model-intel` / suite run) →
verify → report. The `cache-heartbeat-audit` repo skill is absorbed;
`model-intel` (repo skill) and the Columbus-installed `matrix-experiments`
operator skill remain specialist sub-flows. Reads follow the Analytical MCP
Query Contract with a maximum window of 365 days (exemplars 90 days):
`evals.overview`, `evals.metric`, `evals.compare`, `evals.drilldown`,
`evals.exemplars`, `evals.findings`, `evals.registry`, `evals.suites`,
`evals.runs`, `evals.reports`, `evals.budget`, `evals.health`. Writes:
`evals.run.start|cancel`, `evals.annotate` (agent annotations, never gold),
`evals.report.publish`, `evals.finding.ack`. Self-promotion rules apply:
`evals.run.start` obeys `fresh_session_widens` and lineage budgets; a
report published by a session in the lineage of an experiment's proposer
cannot be the readout that authorizes that experiment's live transition
without owner approval (which is required anyway).

*GUI (secondary, read-only, data-scientist grade).* A top-level **Evals**
workspace, sections landing with their backing phase:

1. **Scorecard** (E1 drivers, E2 OEC) — per domain: estimate, CI, n,
   Δ vs previous window, coverage, freshness, maturity; sparkline with
   release markers.
2. **Metric explorer** (E1) — registry-driven time series with CI bands and
   release annotations; small multiples by stratum; histogram/ECDF;
   EB-shrunk Pareto/contribution; SPC control limits; raw vs CUPED toggle.
3. **Experiments analysis** (E3, sequential/power views in E4) —
   pre-registration, power/MDE and expected end, SRM overall and per
   stratum, covariate balance and attrition, forest plot of relative lift
   with FWER/FDR marks, cumulative effect with confidence-sequence bands,
   heterogeneity, non-inferiority guardrails, switchback carryover,
   decision history. Approve/Reject/Pause/Safety Fence stay in the
   governance plane, deep-linked.
4. **Offline evals** (E5) — suite × configuration pass^k matrix with CIs,
   cost-per-success Pareto frontier, per-task discrimination, trial
   drill-down.
5. **Findings** (E3) — digest timeline with evidence and exemplars.
6. **Reports** (E3) — immutable report library.
7. **Budget** (E2) — ledger by scope and window, reservations, spend by job.
8. **Data health** (E0/E1) — lane coverage and drops, projector lag,
   schema versions, judge κ/α with CIs, A/A false-positive rate.

Every chart exposes its resolved query, sample sizes and a stable deep
link; tables export CSV; pages offer "Copy `/matrix:evals` prompt". The
workspace has no mutating controls; owner labeling and approvals live in
the governance plane.

*Reports.* An eval report is an immutable, versioned document of a type
(`experiment_readout`, `periodic_digest`, `investigation`,
`suite_comparison`, `release_impact`). It is Markdown narrative plus typed
blocks (metric table, forest plot, time series, distribution, SRM, pass^k
matrix, exemplars), each bound to a **query snapshot**: resolved query,
registry, engine and schema versions, `as_of_ms`, lane watermarks and
coverage, result payload and content hash. Narrative references values only
through bindings (`{{snap:<block>.<path>}}`, rendered with declared
formatting); the publish lint rejects statistical tokens in free text
(percentages, p-values, CIs, effect sizes, "n=") that are not bindings,
while dates, versions, hashes and identifiers are allowed by grammar.
Reports are superseded, never edited; "re-run now" shows a diff against
current data, citing both watermarks. An `experiment_readout` embeds the
experiment's `experiment_decision_snapshots` row (single source of
decision truth) and is required for any `go`/`no_go` transition once E3
ships.

### Initial metric catalog (registry v1; extensible)

Unit is the session incarnation unless stated; outcome metrics are
evaluated per `task_episode` and clustered by session. Roles: **O** OEC,
**D** driver, **G** guardrail, **Δ** diagnostic. Metrics marked *(inc)*
start `incubating` until their instrumentation is validated.

| Domain | Metric | Definition | Role |
| --- | --- | --- | --- |
| Outcome | `episode_success_rate` | Applicable episodes with final deterministic success and no negative implicit feedback / applicable episodes (task-class aware, matured) | O |
| Outcome | `cost_per_success_usd` | API-equivalent USD / successful applicable episodes (ratio of sums) | O |
| Outcome | `false_completion_rate` | Completion claimed while closure checks fail or a calibrated correction follows | G |
| Outcome | `delivery_closure_rate` | All applicable closure checks satisfied | D |
| Outcome | `interrupt_rate`, `repeat_request_rate`, `correction_rate` *(inc)* | Implicit feedback per user turn | D |
| Outcome | `time_to_success` | Cumulative incidence of success with abandonment/failure as competing risks; RMST | D |
| Outcome | `judge_quality_score` | Calibrated, blinded rubric mean on sampled episodes | D |
| Cost | `tokens_per_success`, `usd_per_episode` p50/p95 | — | D/G |
| Accounts | `quota_utilization`, `quota_expired_share` | Used / available; expired-unused / available (unit: account × window) | D |
| Accounts | `throttle_rate`, `routing_spend_share`, `eval_spend_share` | — | Δ/G |
| Cache | `cache_hit_ratio` | read / (read + write + uncached) | D |
| Cache | `excess_uncached_tokens` | Uncached beyond Provider × idle-gap warm baseline | D |
| Cache | `wasted_cache_write_share` | Known-TTL writes not read within TTL / known-TTL writes (unknown TTL excluded per `req-y10004`) | D |
| Cache | `cold_resume_cost`, `keep_warm_roi` | Cold-resume cost; saved minus spent for keep-warm | D |
| Cache | `first_request_attribution_coverage` | Non-ambiguous wake attribution share | Δ |
| Tools | `tool_error_rate` by class (invalid_args, permission, infra, timeout, too_large) | Per call, clustered | D |
| Tools | `error_retry_loop_rate` | ≥3 consecutive failing calls of the same tool (aligned with `no_mcp_error_loop_rate`) | D |
| Tools | `native_vs_matrix_share`, `tool_latency_p95`, `tool_response_bytes_p95` | — | Δ/G |
| MCP | `mcp_error_rate`, `repeat_help_rate`, `pagination_rate`, `result_too_large_rate`, `mcp_latency_p95` | Existing experiment metrics, same definitions | D/G |
| Footprint | `resident_prefix_tokens` by component | `prompt_footprint` (Matrix-owned components in E0) | D |
| Footprint | `loaded_never_used_tool_share` | Resident Matrix tools never called in session | D |
| Memory | `recall_used_rate` *(inc)* | Recalled/injected memory ids later passed to `memory_get`, cited in a `memory_put` source, or matched by the content scorer on samples | D |
| Memory | `injection_tokens_per_used_memory` *(inc)*, `memory_correction_rate`, `empty_recall_rate` | — | D/Δ |
| Skills | `skill_load_rate`, `skill_bytes` | — | Δ |
| Skills | `skill_adherence_rate` *(inc)* | Per-skill declared deterministic adherence predicate over subsequent facts (e.g. `/matrix:perf` followed by `diagnostics.observability_overview`, no raw-log fallback) | D |
| Delegation | `delegation_pass_k` (offline), `delegation_adoption_rate` | — | O/D |
| Delegation | `tokens_per_delegation`, `wall_time_per_delegation`, `refusal_rate`, `structured_output_invalid_rate`, `escalation_rate` | — | D/G |
| Delegation | `executor_cold_resume_rate` | Delegate-mode executor wakes that were cold | Δ |
| Review | `finding_acceptance_rate` | Fixed / all findings on reviews whose branch merged (unknown counts in the denominator; sensitivity bounds reported) | D |
| Review | `seeded_defect_recall` (offline) | Seeded-defect suites: detected / seeded | D |
| Review | `findings_per_review`, `approve_rate`, `tokens_per_accepted_finding` | — | Δ/D |
| Runtime | `infra_failure_rate` (reap, disconnect, backpressure, prompt loss, crash, quota) | Per session and per turn | G |
| Runtime | `tool_overhead_ms` by Provider × execution mode | — | Δ |
| Post-edit | `post_edit_signal_rate` | Injected / pushed | D |
| UX | `time_to_first_response`, `attention_wait_time` | — | G |
| Evals health | `lane_drop_rate`, `projector_lag`, `label_coverage`, `judge_agreement`, `aa_false_positive_rate`, `budget_burn` | — | G |

### Invariants

1. Evals add no prompt tokens, no resident MCP tools and no synchronous
   work to agent turns; with mode `off` Matrix behaves as before Evals, and
   when enabled the only agent-visible addition is one bounded built-in
   skill descriptor. Fact capture never blocks an emitter.
2. Facts are append-only, typed, schema-versioned and content-free; every
   fact carries the session incarnation, `agent_no`, `session_origin` and
   the release/config digests in force. Facts survive session purge until
   their retention tier expires.
3. Every reported number is reproducible from a resolved query against
   versioned registry, engine and schema; report numbers come only from
   snapshot bindings.
4. Causal claims come only from randomized designs with passing SRM and
   design checks, analyzed with design-matched inference; observational
   analyses are labeled and only open findings or draft proposals.
5. Primary outcome estimates are intention-to-treat; infrastructure
   failures are reported separately and gate validity.
6. Eval-trial, system and automation sessions never enter production
   metrics or live experiment analyses unless a metric declares them.
7. Agent-initiated spend is bounded by Controller-enforced, restart-safe
   reservations; trials cannot spawn unbilled work.
8. Only authenticated human endpoints write gold labels or approve runs,
   experiments and decisions.
9. The Evals workspace is read-only; governance controls live in the
   governance plane.
10. Adding a fact family, metric, scorer, parameter or report block is a
    declaration plus implementation; retiring one never deletes facts.
11. Every estimator is covered by oracle vectors against a declared
    reference implementation and tolerance.
12. Plugins extend metrics, scorers, suites, exporters and views only
    through Core contracts; they cannot write gold labels, bypass budgets,
    set decisions or supply decision-grade estimators, and disabling any
    Evals plugin never affects assignment, exposure or agent turns.
13. Core contains mechanisms and contracts only; heuristics, taxonomies,
    metric definitions, rubrics and suites live in versioned plugins, and
    Core interfaces evolve additively. Experiments pin the plugin versions
    their pre-registered metrics depend on.

### Phases

Each phase is its own change specification with design review against the
code slice it touches.

| Phase | Scope | Release boundary | Exit criterion |
| --- | --- | --- | --- |
| **E0 Fact ledger** | `[evals] mode` with `off` default; envelope; lanes 1–3; async MCP batcher; families in the table above; `evals.sqlite`; retention; price table and `cost`; `account_window` history; `lane_health`; `skills.load` inner op | Controller + full Machine release with protocol > 74 | Durable-source families backfilled as far as sources retain; live lanes running ≥ 7 days with drop rate < 0.1% and projector lag < 5 min; A/A on `time_to_first_response` shows no regression |
| **E1 Engine + registry (drivers)** | `components/evals-stats`, oracle gate, registry with non-outcome metrics, `eval_metric_pack` contract with first-party cache/MCP/tools packs, `evals.*` reads, GUI Scorecard (drivers), Metric explorer, Data health | Controller + Web | Oracle gate green; `evals.overview` within query budgets; analytical query max window parameterized |
| **E2 Labels + budget** | `eval_deriver` contract and first-party episode deriver, `eval_scores`, scorer runtime, first-party deterministic scorers (`content_access: none`), implicit feedback, owner labels and governance-plane labeling, budget ledger and eval account pool, `eval_scorer` contract with read leases, first-party judge plugin with blinding and agreement, OEC metrics, GUI Budget | Controller + Web | Outcome coverage ≥ 80% of applicable episodes; judge agreement measured on ≥ 100 owner labels; budget hard-stop and restart tests green |
| **E3 Reports + findings + skill** | Report model, snapshots, binding lint, deterministic digest job, findings, `/matrix:evals` (amends `req-g10009` to allow a mode-gated catalog entry), Experiments analysis section, Reports, Findings | Controller + Web | Weekly digest report published automatically; readouts required for live experiment decisions |
| **E4 Experiments upgrade** | Declarative layer/parameter registry bound to fixed hook points, wiring existing and new layers, forward-compatible layers + SQLite rebuild, `experiment_unit_assignments`, holdouts as exclusion domains, interference rules, multi-arm inference, sequential CS, design-matched inference, standing A/A | Controller + Web; Machine protocol bump for layers that need Machine dispatch | A switchback cache-policy experiment and a paired review-routing experiment each reach a readout |
| **E5 Offline evals** | `eval_suite` contract, first-party suite plugins, Core runner, `eval_trial` pinning, trial fencing and watchdogs, pass^k, GUI Offline evals | Controller + Web | A ≥ 30-task regression suite runs nightly within budget |
| **E6 Trace mining** | First-party clustering `eval_scorer` plugin under budget and content boundary, cluster → suite promotion with approval | Controller | Cluster precision reported against owner labels |

Order: E0 → E1 → E2 → E3 → E4 → E5 → E6 (E4 may start after E1 once its
inference needs are met; E5 requires E2's budget ledger and E4's
`eval_trial` source).

### Open questions (for owner)

1. Judge sampling rate and daily judge budget (proposal: 5% of applicable
   episodes, stratified by Provider and task class).
2. Auto-approve thresholds and which accounts form the eval pool.
3. Approved provider boundary for content-reading scorers (local/owned
   accounts only, or also third-party APIs).
4. Whether `tool_call` facts cover subagent and swarm transcripts in E0 or
   later.

## Migration / Compatibility

- New tables: PostgreSQL `eval_facts` (unpartitioned), `eval_projector_state`
  in the operational database, registered in `store::copy`; on SQLite these live in `evals.sqlite`. Both backends:
  `eval_scores`, `eval_findings`, `eval_reports`, `eval_report_snapshots`,
  `eval_runs`, `eval_trials`, `eval_budgets`, `eval_budget_reservations`,
  `eval_budget_ledger`, `experiment_parameters`,
  `experiment_unit_assignments`, `usage_account_window_snapshots`. Suite
  content lives in Git.
- `experiment_mcp_call_facts` cutover over three releases: N switches
  experiment reads to `mcp_call` facts with a parity check while still
  writing; N+1 removes all writes and pruning; N+2 drops the table. Every
  step is rollback-safe to its predecessor (`req-6d2w4b`).
- Existing experiment metrics keep their definitions (e.g. error-loop
  threshold 3); any definition change is a new metric version.
- Machine protocol: E0 introduces the telemetry frame at a new protocol
  version above 74 with a full Machine release; Controllers keep accepting
  older Machines, which report reduced lane coverage. E4 layers needing
  Machine dispatch add their own protocol version and fail closed on older
  Machines.
- Plugin contract: `eval_metric_pack`, `eval_deriver`, `eval_scorer` and `eval_suite` are
  added to the plugin-contract kind enum with versioned schemas
  (`components/plugin-contract/*.schema.json`); older Controllers reject
  unknown kinds at catalog validation, as for existing kinds.
- `cache-heartbeat-audit` retires when `/matrix:evals` ships; `model-intel`
  consumes `delegation`/`review_finding` facts instead of `field.ts`
  ledger scans after E2.
- Rollback: projectors resume from watermarks; readers skip unknown
  families and newer schema versions; the governance plane keeps working if
  Evals reads are disabled.

## Delta

### ADDED req-ev0fct: Evals facts are typed, content-free and cover every session

Matrix records evaluation facts for every session incarnation, not only
experiment-assigned sessions, as append-only rows of declared fact families
with a common envelope (session id and creation time, agent number, session
origin, optional trial and episode ids, turn, Provider, model, account,
Machine, execution mode, release and configuration digests) and
closed-vocabulary dimensions. Facts contain no prompt, document, code or
tool-argument content, are not removed by session purge, and expire by
retention tier. Facts are produced by durable-source projectors resumable
from per-family watermarks, by a non-blocking Controller capture channel,
and by protocol-gated Machine telemetry frames; each lane reports emitted,
dropped and lag counts.

- Verified-by: manual:planned for E0 — test:components/store/src/store/eval_facts/tests.rs::every_family_rejects_unknown_dimension_values
- Verified-by: manual:planned for E0 — test:components/server-runtime/src/server/evals/projectors.rs::projector_resumes_from_watermark_without_duplicates
- Verified-by: manual:planned for E0 — test:components/server-runtime/src/server/evals/capture.rs::mcp_call_facts_persist_for_unassigned_sessions_without_blocking

### ADDED req-evefk7: Evals reads its numbers from a local Vela

When a collector is configured and Evals is enabled, the Controller sends
the facts in the ledger to it, in the order the ledger took them. A record
has the fact's envelope, dimensions and measures and nothing else: no
prompt, document, code or tool output. It goes only to a loopback address,
so facts never leave the host this way.

Delivery is at least once and each record carries its fact id as its key, so
a repeated fact counts once. The position advances only after the collector
accepts a whole batch. A refusal or an outage leaves it unchanged, is
reported in `evals.health` as lane `copy.vela`, and never blocks capture,
projection or a turn. On SQLite, which has one writer, a fact is sent within
seconds. PostgreSQL facts wait 60 seconds for transactions that are still
open.

`evals.metric`, `evals.compare`, `evals.overview`, `evals.drilldown` and
`evals.exemplars` compute their numbers from the facts in Vela. They run the
`vela` program on its data directory with limits for rows, bytes, memory and
time. The ledger is the send queue: it holds facts until they are sent and
for `evals.raw_retention_days` after that. It never deletes a fact that was
not sent. There are no local rollups.

A read never gives a wrong number silently. When Vela is not configured, does
not answer, or its answer is not complete, the read fails with an error that
says so. The Controller also looks for a fact that it sent earlier; when Vela
does not have it, the read fails instead of counting zero. Facts that are not
sent yet move the watermark of the response back.

Names in a statement come from the metric registry. Values are quoted by one
function.

- Verified-by: test:src/vela.rs::only_an_answer_that_accepts_all_is_a_success
- Verified-by: test:components/server-runtime/src/server/evals/vela/tests.rs::sqlite_facts_are_copied_once_and_in_order
- Verified-by: test:components/server-runtime/src/server/evals/vela/tests.rs::a_record_has_all_of_a_fact
- Verified-by: test:src/vela.rs::records_leave_only_to_this_host
- Verified-by: test:components/store/src/store/eval_facts/tests.rs::sqlite_eval_ledger_prunes_only_sent_facts
- Verified-by: test:components/server-runtime/src/server/evals/query/sql_tests.rs::values_from_a_request_stay_inside_literals
- Verified-by: test:components/server-runtime/src/server/evals/query/sql_tests.rs::a_store_without_the_sent_fact_or_with_too_many_rows_is_an_error
- Verified-by: test:src/vela/sql/tests.rs::only_a_complete_answer_is_complete

### ADDED req-ev1zer: Evals add no tokens, resident tools or synchronous work to agent turns

Evals collection, projection, scoring, analysis and reporting add no prompt
tokens, no resident MCP tools and no synchronous work to agent turns; fact
capture drops and counts rather than blocking when its channel is full.
Evals is disabled by default; in mode `off` only facts required by running
experiments are captured and no Evals surface or skill is exposed. When
enabled, the only agent-visible addition is one bounded built-in
`/matrix:evals` skill descriptor.

- Verified-by: manual:planned for E0 — test:components/server-runtime/src/server/evals/capture.rs::full_capture_channel_drops_and_counts_without_blocking
- Verified-by: manual:planned for E0 — test:components/server-runtime/src/server/evals/capture.rs::mode_off_captures_only_experiment_required_facts
- Verified-by: manual:planned for E3 — test:src/cowboy_skills_catalog.rs::evals_skill_is_listed_only_when_enabled_and_within_size_limit

### ADDED req-ev2met: Metrics are declared in a versioned registry with lifecycle

Every evals metric is declared once in a versioned registry with domain,
role (OEC, driver, guardrail, diagnostic), statistic, numerator and
denominator over fact families and scores, analysis unit, applicability,
maturity window, direction, default strata, minimum sample size, pre-period
covariate and lifecycle (incubating, active, deprecated, retired). MCP
reads, GUI views, experiment scorecards and reports derive from the
registry. A definition change creates a new metric version; retiring a
metric never deletes facts. The registry reports each metric's sensitivity,
minimum detectable effect at current traffic, label coverage and consumers.

- Verified-by: manual:planned for E1 — check:evals-registry-check
- Verified-by: manual:planned for E1 — test:components/server-runtime/src/server/evals/registry.rs::retired_metrics_are_hidden_but_history_is_queryable

### ADDED req-ev3sta: One analysis engine applies design-matched estimators validated by oracles

Monitoring, experiments, offline evals and reports use one analysis engine
in a leaf crate. It clusters at the randomization unit; uses the delta
method for session units, small-sample cluster-robust or randomization
inference for few clusters, randomization inference with washout for
switchbacks, and paired tests for paired calls; computes (k−1)-df SRM and
controls family-wise error across arms and false discovery across
secondary metrics; applies CUPED only with covariates fixed before
assignment and reports the realized variance reduction; offers fixed-horizon
and always-valid asymptotic sequential inference; and estimates
time-to-event metrics with competing risks. Each estimator matches a
declared reference implementation on shared vectors within a declared
tolerance.

- Verified-by: manual:planned for E1 — check:evals-stats-oracle
- Verified-by: manual:planned for E4 — test:components/evals-stats/src/sequential.rs::asymptotic_confidence_sequence_covers_at_nominal_rate
- Verified-by: manual:planned for E4 — test:components/evals-stats/src/srm.rs::srm_uses_all_arms

### ADDED req-ev4cas: Causal claims require randomized evidence; observational results only open findings

A result is reported as a causal effect only when it comes from a
randomized design whose SRM, balance and design checks pass. Before/after,
changepoint and cross-Provider comparisons are labeled observational, are
stratified by declared confounders, and may only open findings or draft
experiment proposals.

- Verified-by: manual:planned for E1 — test:components/server-runtime/src/server/evals/compare.rs::observational_comparisons_are_labeled_and_cannot_set_a_decision

### ADDED req-ev5nfr: Outcomes are intention-to-treat with infrastructure failures reported separately

Primary outcome estimates count every assigned unit with the outcome it
produced, including infrastructure failures (worker reap, disconnect,
backpressure, prompt loss, crash, quota exhaustion, Provider outage). An
imbalance test on infrastructure-failure rates gates result validity, and
an infrastructure-clean conditional estimate that excludes such units from
numerator and denominator is reported as secondary and labeled conditional.

- Verified-by: manual:planned for E1 — test:components/server-runtime/src/server/evals/outcomes.rs::infra_failures_count_in_itt_and_gate_validity

### ADDED req-ev6scr: Outcome labels are layered, versioned, calibrated and only humans write gold

Episode, turn, delegation and finding outcomes are scored by versioned
scorers with a declared source (deterministic, implicit, judge, agent
annotation, owner label) and maturity. Outcomes are task-class aware:
inapplicable episodes are not applicable rather than failures. Owner labels
are written only through authenticated human endpoints; agent annotations
are never gold. Judges run only on budgeted, Provider-blinded samples and
enter primary metrics only when their agreement with owner labels has a 95%
lower confidence bound above the declared floor on at least 100 labels.
Scores store values and evidence pointers, not content.

- Verified-by: manual:planned for E2 — test:components/server-runtime/src/server/evals/scorers.rs::judge_below_agreement_floor_is_quarantined
- Verified-by: manual:planned for E2 — test:components/server-agent-api/src/server/agent_api/evals_actions.rs::agent_annotations_never_become_owner_labels
- Verified-by: manual:planned for E2 — test:components/server-runtime/src/server/evals/scorers.rs::review_finding_disposition_tracks_later_fix

### ADDED req-ev7exp: Experiments set declared parameters with interference-safe units

Experiment arms set values of declared parameters owned by layers that
dispatch them. An experiment chooses a randomization unit (session,
workspace, account, paired call or switchback time slot) recorded in a
non-cascading unit assignment table; the registry rejects a unit that would
leak treatment through a shared resource the layer declares. Long-running
holdouts are exclusion domains that coexist with one running experiment
per owner and layer. Unknown layers are ignored by older releases.
Governance (approved proposals, AI control policy, transitive
self-promotion denial) is unchanged.

- Verified-by: manual:planned for E4 — test:components/store/src/store/experiments/parameters.rs::unit_leaking_a_declared_shared_resource_is_rejected
- Verified-by: manual:planned for E4 — test:components/server-runtime/src/server/experiments_api.rs::switchback_assigns_by_timeslot_with_washout
- Verified-by: manual:planned for E4 — test:components/store/src/store/experiments/queries.rs::holdout_units_are_ineligible_for_same_layer_experiments

### ADDED req-ev8trk: Offline suites report pass^k and cost per success from isolated, fenced trials

Offline suites are versioned in Git. Each trial runs in a fresh
`eval_trial` session and isolated worktree with no access to other trials,
cannot start delegations, reviews or eval jobs unless the suite declares
them (then charged to the run), and has turn and wall-time watchdogs. Runs
report unbiased pass@k and pass^k only for tasks with more than k valid
epochs, with task-level confidence intervals and paired comparisons, plus
cost per success and per-task discrimination. Infrastructure failures are
retried and not counted as attempts. Trial sessions are excluded from
production metrics and live experiments.

- Verified-by: manual:planned for E5 — test:components/server-runtime/src/server/evals/runner.rs::trials_are_isolated_fenced_and_excluded_from_production
- Verified-by: manual:planned for E5 — test:components/evals-stats/src/pass_k.rs::pass_hat_k_requires_more_than_k_valid_epochs

### ADDED req-ev9bdg: Eval spend is bounded by restart-safe, Controller-enforced budgets

Every judge, classifier, clustering job and offline run reserves an
estimated token and API-equivalent USD cost under a durable operation id
against budget scopes (owner, root-session lineage, run) and rolling
windows before starting. Reservations survive Controller restart and are
released only after the job's workers have exited. Spend is metered per
request or per turn with a declared per-turn bound, and the Controller
stops a job before it can exceed its reservation. Auto-approve thresholds
apply cumulatively across lineage and window; above them owner approval is
required. Eval jobs run only on the owner's eval account pool, with
per-account concurrency limits and an interactive-headroom fence.

- Verified-by: manual:planned for E2 — test:components/server-runtime/src/server/evals/budget.rs::job_is_stopped_before_exceeding_reservation
- Verified-by: manual:planned for E2 — test:components/server-runtime/src/server/evals/budget.rs::reservations_survive_restart_and_release_after_worker_exit
- Verified-by: manual:planned for E2 — test:components/server-runtime/src/server/evals/budget.rs::split_runs_cannot_bypass_cumulative_threshold

### ADDED req-evarep: Eval reports are immutable and bound to query snapshots

An eval report is an immutable, typed document whose data blocks bind to
stored query snapshots (resolved query, registry, engine and schema
versions, as-of time, lane watermarks and coverage, result payload and
content hash). Narrative references values only through snapshot bindings;
publishing rejects statistical tokens in free text that are not bindings.
Reports are superseded, never edited. An experiment readout embeds the
experiment's decision snapshot and is required for live go or no-go
transitions.

- Verified-by: manual:planned for E3 — test:components/server-runtime/src/server/evals/reports.rs::publish_rejects_unbound_statistical_tokens
- Verified-by: manual:planned for E3 — test:components/server-runtime/src/server/evals/reports.rs::report_snapshots_are_content_addressed_and_immutable

### ADDED req-evbgx1: The Evals workspace is read-only and shows statistical context everywhere

The Evals workspace (scorecard, metric explorer, experiments analysis,
offline evals, findings, reports, budget, data health) has no mutating
controls; approvals, emergency stops and owner labeling remain in the
governance plane with deep links. Every estimate is shown with its
interval, sample size, coverage, freshness and maturity; every chart
exposes its resolved query and a stable deep link; experiment views include
power and MDE, SRM, balance, multiplicity-adjusted forest plots and
sequential bands.

- Verified-by: manual:planned for E1 — story:storybook/src/stories/Cowboy/EvalsWorkspace.stories.tsx::Scorecard
- Verified-by: manual:planned for E3 — story:storybook/src/stories/Cowboy/EvalsExperimentReadout.stories.tsx::Readout

### ADDED req-evcmcp: Agents read evals through the analytical query contract

`evals.*` read actions follow the Analytical MCP Query Contract (relative
windows or absolute ranges, resolved query echo, multi-value filters,
inline budgets, cursors, busy refusal) with a maximum window. Write actions (`evals.run.*`,
`evals.annotate`, `evals.report.publish`, `evals.finding.ack`) are
governed, budgeted where they spend, and audited.

- Verified-by: manual:planned for E1 — test:components/server-agent-api/src/server/agent_api/evals_reads.rs::reads_echo_resolved_query

### ADDED req-evdpkg: Evals plugins extend only through Core contracts and trust boundaries

Metric packs, derivers, scorers, offline suites and harness adapters,
exporters, domain views and experiment layer declarations extend Evals as
plugins on the existing plugin lifecycle; Core holds only mechanisms and
versioned, additively evolving contracts. Derivers and content-free scorers
read facts only. Content scorers run only under a Core budget reservation and a
Core-issued redacted read lease, and return scores and facets only.
Plugins cannot write owner labels, approve runs, set experiment decisions
or provide decision-grade estimators; every scorer passes the Core
calibration gate before entering primary metrics. Snapshots record each
contributing plugin's identity and generation. Running experiments pin the
versions of plugins their pre-registered metrics depend on; upgrading or
deactivating a pinned plugin is refused while the experiment runs, and an
unavailable pinned plugin yields an inconclusive decision. Deactivating an
Evals plugin hides its metrics and capabilities, keeps its facts, and never
affects assignment, exposure or agent turns.

- Verified-by: manual:planned for E2 — test:components/server-runtime/src/server/evals/scorers.rs::plugin_scorer_without_reservation_or_lease_is_refused
- Verified-by: manual:planned for E2 — test:components/server-runtime/src/server/evals/scorers.rs::plugin_scorer_cannot_emit_owner_labels
- Verified-by: manual:planned for E1 — test:components/server-runtime/src/server/evals/registry.rs::deactivated_metric_pack_hides_metrics_and_keeps_facts
- Verified-by: manual:planned for E4 — test:components/store/src/store/experiments/parameters.rs::pinned_plugin_cannot_change_while_experiment_runs
- Verified-by: manual:planned for E4 — test:components/store/src/store/experiments/parameters.rs::declared_layer_binds_to_existing_hook_point_without_core_change

## Verification

- Verified-by: manual:Each phase change records its own verification; this umbrella closes after E3 with registry v1, reports and GUI live on Workshop, and records E4–E6 as follow-up phase changes.
