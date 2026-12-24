# Matrix Evals E1: analysis engine, metric registry, reads and workspace

## Amendment, 2026-12-23: no rollups

The reads compute from the facts in Vela (`chg-1sq9ck`, `req-evefk7`). The
session-daily grain of section 2 and the tiers and routing of section 4 are
history: their tables, sealing, maintenance and store API do not exist any
more. In the response shapes of section 5, `tier`, `covered`,
`ci_unavailable: "hourly_tier" | "session_tier_not_covered"`, the
`resolution` and `count` of release markers, `sampling.limit`,
`sampling.truncated` and `rollups` in `evals.health` are gone. `vela` in
`evals.health` is new. The requirements below are the current ones.

## Context

Phase E1 of the approved umbrella `chg-1sq9ck`
(`specs/changes/chg-1sq9ck-matrix-evals/spec.md`, sections "Optionality and
extension boundary", "L2 — Metric registry", "L3 — Analysis engine", "L7 —
Surfaces", "Initial metric catalog", "Phases"). E0a (`chg-r170fm`) is live on
Workshop in `monitor` mode: `evals.sqlite` holds about 420k facts since
2026-09-14, hourly and daily rollups are maintained every 5 minutes, and
capture has dropped 0 facts. E0b (Machine telemetry frame) is not a
prerequisite: E1 metrics use only families E0a already fills. Grok account
windows are out of scope (owner decision, 2026-12-12).

Facts established at `9665844ba` (paths relative to repo root):

- Statistics live in `components/store/src/store/experiments/stats.rs`
  (1020 lines): Clopper-Pearson, two-arm SRM χ², session-cluster bootstrap
  (`bootstrap_ratio_of_means`, `bootstrap_mean_diff`, SplitMix64 seeded by
  SHA-256), `evaluate_insitu_v1_json`, `evaluate_operational_guardrail_window`
  (the only user of a store type, `GuardrailsSpec`). Production caller:
  `queries_metrics.rs` (via re-exports in `experiments.rs:17-23`). No delta
  method, CUPED, EB shrinkage or SPC exists. No reference implementation is
  in the repo; `insitu_v1_vectors.json` is synced from an external repo.
- Rollups (`eval_facts/rollups.rs:50-106`) group by provider, model,
  account_id, machine_id, execution_mode, session_origin and the family's
  `rollup_dims`; stats per measure are `count, sum, sumsq, min, max` plus log2
  histograms (per-measure `count` counts facts where the measure is present).
  They carry **no session identity and no owner**, so no cluster-robust
  interval can be computed from them.
- `eval_session_envelope` (`eval_sources/context.rs:40`) can produce a
  `session_id` without `session_created_at_ms` when the session context is
  gone.
- Capture-lane `lane_health` facts are installation totals without a family
  (`capture.rs:274`); the `lane_health.family` vocabulary lists projector
  families only. Release-marker rollups keep bucket counts, not timestamps.
- `dims`/`measures`/`stats` are TEXT decoded in Rust; no SQL JSON
  extraction. SQLite ledger: one writer, three readers. PG: main pool.
- `evals.health` (`server-runtime/src/server/evals/health.rs`) is the only
  read; its wiring (route, `operator_diagnostics()` auth, control catalog,
  `diagnostics_route()`, `contracts/agent-api-coverage.json`) is the template
  for every new read. `evals.mode` is restart-only, read via
  `store.evals_mode()`. Product Operators see only their own and unowned
  sessions (`components/store/src/product_auth.rs:151`).
- The Analytical Read Query Contract (`docs/agent-api.md:967-1045`,
  `src/analytical_query.rs`, `req-v10009`) fixes windows at 5m..30d, a 1.5 s
  deadline, a 65,536-point budget, per-scope reader admission, `resolved_query`
  echo and ≤ 10 KiB compact defaults. `trend_bucket_ms`
  (`analytical_query.rs:188`) `expect`s windows ≤ 84 d and the pinned-range
  resolver (`:123`) hardcodes the 30 d ceiling.
- Existing experiment MCP metrics (`queries_metrics.rs:105-371`) exclude
  subagent calls, define pagination over `calls.result`/`cowboy_call_result`
  calls only, and compute p95 from sorted exact durations.
- Plugin kinds are closed in `components/plugin-sdk/src/lib.rs:92-103`,
  `components/plugin-contract/schema.json:30` and
  `components/provider-ui/src/pluginKinds.ts`; `authentication_provider` is
  the precedent for a declarative, Controller-only kind. The Controller
  Catalog decodes `PluginKind` as a closed enum at startup
  (`src/plugin_catalog.rs:891`), and `tools/publish-plugin-release.ts:53`
  rejects release schemas above 8.
- Adding a Cargo workspace member requires its manifest in every filtered
  Nix source tree (`flake.nix:259`, `:367`; release-source gate
  `justfile:1073`).
- Web (`web/`, React 19 + MUI 7) has no router, no chart library (only
  `observability/InlineSparkline.tsx`) and no CSV helper. Observability,
  Usage and Experiments are Settings v4 sections; all ten Settings shortcuts
  are taken. Desktop workspace tabs hold sessions and `draft:<id>`
  (`web/src/desktop/workspaceTabs.ts`, built and pruned in
  `web/src/app/useAppDesktopTabs.tsx:223`); mobile Settings sections are a
  closed `MobileSettingsSection` union. Web ships as `.#cowboy-web-release`
  independently of the Controller.
- TS-registry → generated-artifact pattern with a byte-equality gate exists:
  `observability/signal-codes.toml` → `tools/generate-signal-codes.ts` →
  `just failure-signals-check`.

## Options & Trade-offs

| Question | Option | Verdict |
| --- | --- | --- |
| Interval source | Compute CIs from raw facts per request | Rejected: 300k+ rows per week decoded in Rust breaks the 1.5 s budget |
| | Add a session × day rollup grain | **Chosen**: per-cluster sums and histograms are all the delta method and cluster bootstrap need |
| Pack distribution | First-party packs compiled into the Controller | Rejected by the umbrella: packs must be deactivatable and pinned by generation digest |
| | `eval_metric_pack` plugin kind, Controller-only, declarative | **Chosen**, following `authentication_provider`, with a new release envelope schema so predecessors never decode it |
| Oracle | Rust-only property tests | Rejected: umbrella invariant 11 requires an independent reference |
| | Python reference (numpy/scipy) in the dev shell regenerating committed vectors | **Chosen** |
| Charts | Add a chart library (visx, uPlot, ECharts) | Rejected: `bundle_growth_bytes: 0` budget and five chart forms only |
| | Hand-rolled SVG primitives in a lazy chunk | **Chosen** |
| Workspace placement | New Settings v4 section | Rejected: shortcut space exhausted; Settings panes are narrow for small multiples |
| | Singleton desktop workspace tab `evals` (like Drafts) + mobile Settings route | **Chosen** |
| CUPED toggle in Metric explorer | Ship now | Deferred to E4: no assignment exists for observational monitoring series, so CUPED has no pre-period anchor |
| Legacy MCP metric parity | Reproduce `queries_metrics.rs` exactly | Rejected: needs subagent identity E0a does not record and exact durations; E1 metrics are new, versioned definitions with documented differences |

## Decision

### 1. `components/evals-stats` (crate `cowboy-evals-stats`)

Leaf crate (deps: `serde`, `serde_json`, `sha2` only; no store/server
crates), lints as `components/signal-codes/Cargo.toml`; added to workspace
`members`, `[workspace.dependencies]`, every filtered Nix source tree that
lists workspace manifests, `justfile` `rust_test_args`, and
`tools/check-module-layers.ts` `CRATES`.

**Move (behaviour-preserving):** everything in `experiments/stats.rs` except
`evaluate_operational_guardrail_window` and `evaluate_insitu_v1_json` (which
stay in the store and call the crate). `experiments.rs` re-exports keep every
existing caller compiling unchanged; `insitu_v1_vectors.json` tests stay
green without edits to the vectors.

**New estimators** (deterministic; inputs are per-cluster aggregates keyed by
session incarnation):

| Function | Estimator |
| --- | --- |
| `ratio_estimate(&[ClusterSums]) -> RatioEstimate` | Σx = 0 → `estimate: null`, reason `no_exposure`. R = Σy/Σx; with G ≥ 2 clusters, delta-method variance `G/(G−1) · Σ(yᵢ − R xᵢ)² / (Σx)²` and normal 95% CI; G < 2 → `ci: null`, reason `insufficient_units`. Returns keyed influence values ψᵢ = `(yᵢ − R xᵢ)/Σx` |
| `proportion_estimate(&[ClusterSums])` | Same point estimate; for 0 < R < 1 the CI is the delta method on the logit scale (SE_logit = SE/(R(1−R))), back-transformed. R ∈ {0, 1} → `ci: null`, reason `boundary` (the clustered variance is degenerate; no unclustered fallback, per `req-e1cstr`) |
| `mean_per_unit(&[ClusterSums])` | Ratio estimate with xᵢ = 1 for every eligible cluster (exposure = units) |
| `difference(a: &RatioEstimate, b: &RatioEstimate) -> DiffEstimate` | Inputs are both estimates with keyed influences. Absolute Δ = R_b − R_a with variance `G/(G−1)·Σ(ψ_bᵢ − ψ_aᵢ)²` over the **union** of clusters (absent side ψ = 0; G = union size), so sessions shared across windows or strata are handled. Relative: log(R_b/R_a) with influences `ψ_bᵢ/R_b − ψ_aᵢ/R_a`, CI back-transformed to `R_b/R_a − 1`; R_a ≤ 0 or R_b ≤ 0 → relative `null`, reason `nonpositive_baseline` |
| `histogram_quantile(&Log2Hist, q)` | Quantile from merged log2 buckets with log-linear interpolation inside the bucket (bucket 0 = exactly 0); reports `resolution: "log2"` (the true quantile lies in the same bucket) |
| `quantile_estimate(&[ClusterHist], q, seed)` | Point from the merged histogram; CI by cluster bootstrap, B = 1000, SplitMix64 seeded by SHA-256 of `seed`, percentile interval; G < 2 → `ci: null` |
| `quantile_difference(a, b, q, seed)` | Paired cluster bootstrap: each draw resamples the **union** of session incarnations once and recomputes both sides from that draw; percentile CIs for absolute and relative differences |
| `eb_beta_binomial(&[(events, trials, deff)])` | Effective counts `events/deff`, `trials/deff`, `deff = max(1, clustered var / binomial var)`, `deff = 1` when the binomial variance is 0. Prior (α, β) by marginal maximum likelihood of the beta-binomial on effective counts (method-of-moments start, bounded Newton). Fewer than 3 strata with trials > 0, non-convergence, or a boundary MLE (α+β → ∞) → `shrunk: null`, reason `eb_unsupported` |
| `eb_normal(&[(estimate, se)])` | Normal-normal shrinkage with τ² by the DerSimonian–Laird moment estimator (heteroskedastic, floored at 0); strata without an SE are excluded; fewer than 3 strata with an SE → `shrunk: null`, reason `eb_unsupported` |
| `laney_p_chart(baseline, points)` | Proportions only. Center p̄ = pooled Σy/Σx over baseline days; zᵢ = (pᵢ − p̄)/√(p̄(1−p̄)/nᵢ); σ_z = mean moving range of baseline zᵢ / 1.128; limits `p̄ ± 3 σ_z √(p̄(1−p̄)/nᵢ)` clamped to [0, 1]. p̄ ∈ {0, 1} or σ_z = 0 → `control: null`, reason `degenerate_baseline` |
| `xmr_chart(baseline, points)` | Ratios, means and quantiles; **daily** estimates for both baseline and plotted points; limits `x̄ ± 2.66 · MR̄`; MR̄ = 0 → reason `degenerate_baseline` |

`ENGINE_VERSION: &str` (starts `"1"`) is bumped by any estimator change and
echoed in every evals response.

**Oracle.** `tools/evals-oracle/reference.py` (numpy + scipy from a
`python3.withPackages` added to the dev shell) implements every new
estimator independently (including a Python SplitMix64 so bootstrap
intervals match exactly) and writes
`components/evals-stats/oracle/vectors.json` (inputs, expected outputs,
per-field tolerance: 1e-9 relative for closed forms, 1e-6 for iterative EB,
exact for bootstrap). `just evals-stats-oracle` regenerates into
`$TMPDIR`, fails on any diff against the committed file beyond tolerance,
then runs `cargo nextest run -p cowboy-evals-stats oracle`; it joins
`check-gate` as a foreground step. Vectors cover: ≥ 3 cluster sizes, G ∈
{1, 2, 30, 500}, zero total exposure, zero-denominator clusters, R ∈ {0, 1},
empty histograms, q ∈ {0.5, 0.95, 0.99}, overlapping-cluster differences
(ratio and paired quantile), non-positive baselines, EB with 1, 2 and 50
strata, EB with zero-variance cells and strata lacking an SE, SPC with
constant and all-zero baselines.

### 2. Session-daily rollup grain

Additive DDL in PG `migrations/0128_eval_session_rollups.sql` and
`migrations/evals_sqlite/0002_eval_session_rollups.sql` (identical modulo
`BIGINT`→`INTEGER`):

```sql
CREATE TABLE eval_rollups_session_daily (
  family TEXT NOT NULL, bucket_start_ms BIGINT NOT NULL,
  session_id TEXT NOT NULL, session_created_at_ms BIGINT NOT NULL,
  dims_key TEXT NOT NULL, dims TEXT NOT NULL, n BIGINT NOT NULL, stats TEXT NOT NULL,
  PRIMARY KEY (family, bucket_start_ms, session_id, session_created_at_ms, dims_key));
CREATE INDEX eval_rollups_session_daily_time ON eval_rollups_session_daily (bucket_start_ms, family);
CREATE TABLE eval_session_rollup_days (
  family TEXT NOT NULL, day_start_ms BIGINT NOT NULL,
  state TEXT NOT NULL,                 -- materialized | sealed
  source_facts BIGINT NOT NULL,        -- raw facts with full session identity folded
  excluded_facts BIGINT NOT NULL,      -- facts lacking session_id or session_created_at_ms
  materialized_at_ms BIGINT NOT NULL,
  PRIMARY KEY (family, day_start_ms));
```

`dims_key`/`dims`/`stats` use exactly the existing hourly encoding
(`rollups.rs:50-106`). Only facts with **both** `session_id` and
`session_created_at_ms` are folded; the rest are counted in
`excluded_facts` and surfaced as coverage.

**Sealing.** Raw-fact retention (E0a `run_purge_sweeper`) moves its cutoff
down to the start of a UTC day, so a day is either wholly retained or wholly
pruned. Before a day's raw facts are pruned its `eval_session_rollup_days`
rows become `sealed`; sealed days are never recomputed. A late fact that
lands in a sealed day is counted in `lane_health`-style counter
`session_daily_late_facts` (reported by `evals.health`) and not folded.

**Maintenance** (`server/evals/maintenance.rs`, same 5-minute slot):

- Work unit = `(family, UTC day)`, deduplicated from dirty hours (E0a dirty
  marks are not consumed by this tier; it keeps its own
  `eval_session_rollup_dirty(family, day_start_ms)` marks set by the same
  `mark_eval_rollup_dirty` call path).
- Each unit reads that day's raw facts through a **read connection** in
  keyset pages, folds in memory, then replaces the day's rows, upserts the
  `eval_session_rollup_days` row and clears the dirty mark in **one short
  write transaction** (aggregated rows only).
- Per tick: at most 200,000 raw rows read and 10 s elapsed across units;
  remaining units carry over.
- **Backfill and reconciliation**: each tick also checks up to 14
  `(family, day)` pairs within raw retention whose `eval_session_rollup_days`
  row is missing or whose `source_facts + excluded_facts` differs from the
  current raw count for that family and day (one indexed `COUNT` per pair),
  newest first, and marks them dirty. This both backfills history and
  repairs days a predecessor Controller rolled up during a rollback.
- Retention: `eval_rollups_session_daily` and `eval_session_rollup_days`
  older than `evals.hourly_retention_days`.

All tables are registered in `EVAL_LEDGER_TABLES`, the copy contract, both
`PUBLISHED_EVALS_SQLITE_MIGRATIONS` and the PostgreSQL published-migration
checksum list, and the PG/SQLite parity test.

Store API (t3): `upsert_eval_session_rollups_for_day`,
`seal_eval_session_rollup_days_before`, `prune_eval_session_rollups_before`,
`eval_session_rollup_coverage(families) -> per-family covered day ranges`,
`eval_session_rollup_rows(families, from_day, to_day, page)` and
`eval_rollup_rows(tier, families, from_ms, to_ms, page)` (keyset on the
primary key, 5,000-row pages, all taking a caller-supplied read snapshot
handle), `eval_rollup_complete_through_ms()`, `begin_eval_read_snapshot()`
(SQLite: one read transaction on a reader connection; PG: `REPEATABLE READ
READ ONLY` transaction).

### 3. `eval_metric_pack` plugin kind and the registry

**Kind.** New `PluginKind::EvalMetricPack` (`eval_metric_pack`),
Controller-only and declarative, following every `authentication_provider`
special case (plugin-sdk enum/payload/validation, `payload_range`, pack
dispatch in `cowboy-plugin-pack`, `schema.json`, `pluginKinds.ts`,
`plugin_catalog.rs`, `plugin_activation.rs`, store install row,
`upgrade_api.rs` filter, wire exclusion from Machine install,
`tools/check-plugin-components_test.ts`, `provider-ui/validate-packages.ts`).
Entry point `pack.json`.

**Release envelope.** `minimum_release_schema(EvalMetricPack)` is a new
release envelope schema **9**; `tools/publish-plugin-release.ts` accepts
schema 9 only for this kind. Predecessor Controllers skip envelopes with an
unknown schema before decoding the kind, so a published pack never reaches
their closed `PluginKind` decoder (verified by a test that runs the
predecessor's envelope filter over a schema-9 artifact).

**Authority and modes.** Metric packs are declarative and read-only, so
they are available in `monitor` and `full` (amending the umbrella's
placement of "metric packs" under `full`; scorers and suites stay in
`full`). Selection uses the existing Controller-scoped activation path of
`authentication_provider`: an admin Operator activates an exact version +
generation digest; deactivation hides the pack's metrics and keeps facts.
Publication alone never changes the active registry.

**Payload** (`matrix.eval_metric_pack/v1`; serde types in plugin-sdk,
`deny_unknown_fields`):

```jsonc
{
  "schema": "matrix.eval_metric_pack/v1",
  "registry_api": 1,
  "metrics": [{
    "id": "cache_hit_ratio",              // [a-z0-9_]{1,48}; exposed as "<plugin id>/<id>"
    "version": 1,                         // a definition change bumps it
    "title": "Cache hit ratio", "description": "…",
    "domain": "cache",                    // [a-z_]{1,24}
    "role": "driver",                     // driver | guardrail | diagnostic (oec reserved for E2)
    "statistic": "proportion",            // proportion | ratio | mean_per_unit | quantile
    "numerator":   {"family": "turn", "sum": ["cache_read"], "where": {}},
    "denominator": {"family": "turn", "sum": ["cache_read", "cache_write", "uncached_input"], "where": {}},
    "quantile": null,                     // q in (0,1) when statistic = quantile
    "unit": "ratio",                      // ratio | percent | tokens | ms | bytes | usd | count
    "direction": "higher_is_better",      // higher_is_better | lower_is_better | neutral
    "population": {"session_origin": ["interactive", "managed_child"]},
    "strata": ["provider", "model", "execution_mode"],
    "min_units": 30,
    "guardrail": null,                    // {"threshold": x, "breach": "above"|"below"} when role = guardrail
    "lifecycle": "active",                // incubating | active | deprecated | retired
    "owner": "matrix"
  }]
}
```

**Term semantics.** A term is `{family, where, and exactly one of}`:
`"sum": [measures]` (sum of those measures), `"count": "$facts"` (fact
count `n`), or `"count": "<measure>"` (facts where that measure is present,
from the per-measure `count`). `where` maps a dimension (envelope rollup
dims or the family's `rollup_dims`) to a non-empty list of allowed values.

**Semantic validation** (`components/store/src/store/eval_facts/metric_registry.rs`,
used at activation and at startup):

- Family exists; measures exist; `where` and `strata` dims are rollup dims;
  values are in the closed vocabulary (Bool → `true|false`; Token48 → any
  valid token).
- `proportion`: same family on both terms; numerator `where` implies
  denominator `where` (for every denominator dim the numerator restricts the
  same dim to a subset); and either both terms are counts of the same kind,
  or both are sums with the numerator's measures a subset of the
  denominator's (distinct measures; all E0a measures are non-negative).
- `ratio`: any two terms; `mean_per_unit`: numerator only; `quantile`:
  numerator only with `sum` of exactly one histogram measure.
- Every declared stratum must be a rollup dim of **every** term's family
  (envelope dims always qualify).
- Ids unique within the pack.

Activation of an invalid generation is refused with the first error; at
startup an active pack that no longer validates is excluded and listed
under `registry.rejected` in `evals.health`.

**Runtime registry** (`server/evals/registry.rs`, t2): built at startup and
rebuilt on every Controller plugin activation change (hooked where the
Catalog publishes its activation snapshot); validation happens before the
`Arc` swap, so readers see either the old or the new registry.
`registry_digest` = SHA-256 over sorted `(plugin id, version, generation
digest)`. `retired` metrics are omitted from every read except
`evals.registry`.

**Population.** A query's `session_origin` filter is **intersected** with
the metric's declared population; it can narrow but never widen it
(umbrella invariant 6).

**Authoring.** Types in `evals/registry/schema.ts`; packs authored as
`evals/packs/<plugin-id>.ts`; `tools/generate-eval-packs.ts` writes
`plugins/<plugin-id>/pack.json` (+ `plugin.json` scaffold committed by
hand). `just evals-registry-check` = generator `--check` (byte equality) +
`cargo nextest run -p cowboy-store first_party_eval_packs_validate`; joins
`check-gate`.

**First-party packs (v1).** Definitions below are normative. They are new
definitions, not ports of `queries_metrics.rs`: they include managed
children (no subagent identity exists in E0a facts) and quantiles have log2
resolution; `docs/evals.md` documents these differences.

| Pack | Metric | Statistic | Numerator / denominator | Role |
| --- | --- | --- | --- | --- |
| `evals-cache` | `cache_hit_ratio` | proportion | turn sum `cache_read` / turn sum `cache_read, cache_write, uncached_input` | driver ↑ |
| | `uncached_input_per_turn` | ratio | turn sum `uncached_input` / turn count `uncached_input` | driver ↓ |
| | `cache_write_per_turn` | ratio | turn sum `cache_write` / turn count `cache_write` | diagnostic ↓ |
| | `cold_wake_rate` | proportion | cache_event count `$facts` {kind: wake_classified, outcome: cold} / {kind: wake_classified, outcome: warm, cold} | driver ↓ |
| | `renewal_rate` | proportion | turn count `$facts` {renewed: true} / turn count `$facts` | diagnostic ↓ |
| `evals-tools` | `tool_error_rate` | proportion | tool_call count `$facts` {status: failed} / {status: completed, failed} | driver ↓ (strata + `tool_origin`, `tool_kind`) |
| | `tool_retry_rate` | proportion | tool_call count `$facts` {retry_of_same_tool: true} / tool_call count `$facts` | driver ↓ |
| | `tool_latency_p95` | quantile 0.95 | tool_call sum `duration_ms` | guardrail ↓ |
| | `tool_response_bytes_p95` | quantile 0.95 | tool_call sum `response_bytes` | diagnostic ↓ |
| | `native_tool_share` | proportion | tool_call count `$facts` {tool_origin: native} / tool_call count `$facts` | diagnostic → |
| `evals-mcp` | `mcp_error_rate` | proportion | mcp_call count `$facts` {status: error, timeout} / mcp_call count `$facts` | driver ↓ |
| | `repeat_help_rate` | proportion | mcp_call count `$facts` {mode: help, repeat_help: true} / {mode: help} | driver ↓ |
| | `pagination_rate` | proportion | mcp_call count `$facts` {inner_op: calls.result, paginated: true} / {inner_op: calls.result} | diagnostic ↓ |
| | `result_too_large_rate` | proportion | mcp_call count `$facts` {error_code: result_too_large} / mcp_call count `$facts` | driver ↓ |
| | `mcp_latency_p95` | quantile 0.95 | mcp_call sum `duration_ms` | guardrail ↓ |

Guardrail thresholds in v1 are `null` (descriptive only) until E3 findings
consume them. Population for all: `interactive`, `managed_child`. Strata for
all: `provider`, `model`, `execution_mode` plus the noted family dims.

### 4. Tiers, windows and the query contract

`src/analytical_query.rs` gains `TimeRangeLimits { min_window_ms,
max_window_ms, default_window }` passed by each caller through validation,
`resolve_pinned` and `trend_bucket_ms` (which gains steps of 14 d, 30 d and
90 d and returns the smallest step giving ≤ 12 buckets instead of
`expect`ing); existing callers pass today's constants and keep their
behaviour (tested), with new tests at 85 d and at the Evals maximum.

Evals tiers:

| Tier | Source | Max window | Used for |
| --- | --- | --- | --- |
| `session_daily` | `eval_rollups_session_daily` | 365 d, and only where covered | every estimate with a CI; daily series |
| `hourly` | `eval_rollups_hourly` | 7 d | hourly series: point estimates only, `ci_unavailable: "hourly_tier"` |
| `daily` | `eval_rollups_daily` | 3650 d | point estimates where `session_daily` does not cover the whole window, `ci_unavailable: "session_tier_not_covered"` |
| `raw` | `eval_facts` | `raw_retention_days` (90 d) | exemplars and release-marker timestamps |

**Routing.** An estimate uses `session_daily` only when
`eval_session_rollup_coverage` shows every family of the metric materialized
or sealed for **every** day of the window; otherwise the **entire** window
is answered from `daily` as a point estimate (never a CI over a partial
window). The response states `tier` and, when not covered, the covered range.
`mean_per_unit` needs session identity for its exposure, so on `hourly` and
`daily` it returns `estimate: null` with reason
`session_identity_unavailable` (series points, deltas and comparisons
included); quantile, ratio and proportion point estimates on those tiers
are unaffected.

**Windows.** Day tiers support only UTC-day-aligned bounds: `window=<N>d`
ends at the end of the current UTC day; exact `from_ms/to_ms` are expanded
to whole UTC days and the response sets `resolved_query.window.aligned:
true` with the expanded bounds (never silently). The current day is
included and marked `partial: true`; buckets after `complete_through_ms`
are `partial`. Hourly series accept hour-aligned bounds the same way.

**Snapshot reads.** Every read (both comparison sides, all pages, coverage
and watermarks) runs inside one `begin_eval_read_snapshot()`.

**Budgets.** 1.5 s deadline per request. Point budget 65,536 where one point
= one decoded rollup row, one raw fact row, or 1,000 bootstrap
cluster-resamples. Each family's rows are scanned once per request and
shared by every metric that uses the family. A metric whose input scan was
truncated returns `estimate: null`, reason `budget_exhausted`, and is listed
in `budget.exhausted`; responses are never errors for budget reasons.

**Admission.** Shared `EVALS_READ` admission (2 permits, 1 s wait, per-scope
token bucket burst 4 / 1 per s) → 429 `BUSY_ERROR` + `Retry-After: 2`.
Identical in-flight reads (same canonical query minus `as_of_ms`, same
scope, registry digest and `complete_through_ms`) are coalesced; there is no
response cache, and each caller gets its own `as_of_ms`. `Cache-Control:
no-store`. Mode `off` → 409 `{"error":"evals_off"}` for every evals read
except `evals.health`.

**Auth and scope.** Aggregate reads use `operator_diagnostics()` like
`evals.health` (installation-wide aggregates; rollups have no owner
dimension). `evals.exemplars` additionally applies the principal's session
visibility predicate (`product_auth.rs`) **before** sampling and counting,
so a product Operator only receives sessions they may see; admin Operators
see all.

**Compact output.** `detail=compact|full` (default `compact`). Compact
responses are capped at 10 KiB **serialized**: sparklines are opt-in
(`include=sparkline`), breakdowns ≤ 10 rows, no distributions; when the cap
would be exceeded, trailing items are dropped and `omitted: {<field>:
count}` reports them. The Web client sends `detail=full` (cap 256 KiB).

**Continuation.** Cursors (`analytical_query::encode_cursor`) bind scope,
the pinned resolved bounds, filter hash, `registry_digest` and
`complete_through_ms`; any mismatch → `CURSOR_ERROR`. `next_cursor` is
derived from the last row actually returned after trimming.

Common `resolved_query` fields: `window` (`ResolvedTimeRange` + `aligned`),
`tier`, `filters`, `detail`, `registry_digest`, `engine_version`, `packs:
[{id, version, generation_digest}]` for packs whose metrics appear,
`as_of_ms`, `complete_through_ms`. Filters (CSV, ≤ 16, `all` alone):
`provider`, `model`, `execution_mode`, `session_origin` (intersected with
the population), `account_id`, `machine_id`.

**Units and counts.** Per metric, per cluster `(session_id,
session_created_at_ms)` (per bucket for series): numerator and denominator
term values. `n_units` = clusters with denominator > 0 (`ratio`,
`proportion`), with any numerator row (`mean_per_unit`), or with a
histogram count > 0 for the measure (`quantile`); `n_events` = denominator
term value for count terms, the denominator's measure counts for sum terms,
and the histogram count for quantiles. `excluded` reports facts without
full session identity (`excluded_facts`) and, for sum terms, facts lacking
the measure (`n − count`). When `n_units < min_units`: estimate returned,
`ci: null`, reason `insufficient_units`.

**Coverage.** `coverage: {projector_lag_ms, capture_drop_rate,
capture_scope, excluded_facts}`: `projector_lag_ms` is the max cursor age of
the metric's projected families (or `null` for capture-only families);
`capture_drop_rate` is installation-wide capture loss in the window, with
`capture_scope: "installation"` (per-family capture loss is not recorded in
E0a and is not claimed).

### 5. Read actions

All under `components/server-runtime/src/server/evals/`, one module each,
wired like `evals.health` (route in `server-routes/src/lib.rs`,
`operator_diagnostics()`, control catalog, `diagnostics_route()`,
`contracts/agent-api-coverage.json`, `docs/evals.md`). Shared types in
`evals/query/`.

**`evals.registry`** `GET /api/evals/registry` (`cursor`, `limit` ≤ 50
metrics per page, default 20; `detail`): `{schema:"matrix.evals.registry/v1",
resolved_query, packs:[{id, version, generation_digest}], metrics:[decl +
"id":"<plugin>/<metric>" + "pack"], rejected:[{id, version, error}],
strata:{<dim>:[values]|"token"}, next_cursor}`.

**`evals.overview`** `GET /api/evals/overview` (`window` default `7d`,
max 90 d; `domain` CSV; filters; `include=sparkline`; `detail`):

```jsonc
{"schema":"matrix.evals.overview/v1","resolved_query":{},
 "domains":[{"domain":"cache","metrics":[{
   "metric":"evals-cache/cache_hit_ratio","version":1,"role":"driver","unit":"ratio",
   "direction":"higher_is_better","lifecycle":"active","tier":"session_daily",
   "estimate":0.91,"ci":[0.9,0.92],"ci_method":"delta_logit","ci_unavailable":null,
   "n_units":812,"n_events":9120,"excluded":{"no_session_identity":0,"measure_absent":0},
   "delta":{"previous":{"from_ms":0,"to_ms":0},"estimate":0.01,"ci":[-0.002,0.022],
            "relative":{"estimate":0.011,"ci":[-0.002,0.024]},"observational":true},
   "coverage":{"projector_lag_ms":1200,"capture_drop_rate":0.0,"capture_scope":"installation","excluded_facts":0},
   "sparkline":[{"bucket_start_ms":0,"estimate":0.9,"partial":false}]}]}],
 "release_markers":[{"at_ms":0,"component":"controller","change":"version","resolution":"exact"}],
 "omitted":{},"budget":{"points":0,"exhausted":[]}}
```

`delta` compares with the immediately preceding window of equal length via
`difference` / `quantile_difference` (shared clusters handled); it is
`null` with a reason when either side lacks a CI-bearing tier. Sparkline
(opt-in in compact, always in full): ≤ 12 equal buckets. Release markers ≤
20, newest first: exact timestamps from raw `release_marker` facts within
raw retention, otherwise day-bucket counts with `resolution: "day"`.

**`evals.metric`** `GET /api/evals/metric` (`metric` required; `window`
default `28d`; `granularity=auto|hour|day` — auto = hour when window ≤ 3 d;
`by` = one declared stratum; `include` CSV of `series,distribution,control`
default `series`; filters; `detail`):

```jsonc
{"schema":"matrix.evals.metric/v1","resolved_query":{},"metric":{/* decl */},
 "summary":{"estimate":0,"ci":[0,0],"ci_method":"delta","n_units":0,"n_events":0,"excluded":{}},
 "series":[{"stratum":null,"points":[{"bucket_start_ms":0,"estimate":0,"ci":[0,0],"n_units":0,"partial":false}]}],
 "distribution":{"measure":"duration_ms","resolution":"log2",
   "buckets":[{"lower":0,"upper":1,"count":0}],"ecdf":[{"upper":1,"p":0.1}]},
 "control":{"method":"laney_p","baseline":{"from_ms":0,"to_ms":0},"center":0,
   "points":[{"bucket_start_ms":0,"lcl":0,"ucl":0,"signal":false}],"observational":true},
 "release_markers":[],"omitted":{},"budget":{}}
```

With `by`, series holds the top 8 strata — ranked by `n_events`
(denominator value, or histogram count for quantiles) — plus `"other"`.
`distribution` only for quantile metrics (merged histogram of the
numerator measure). `control` uses daily points and a baseline of the 28
days before the window: `laney_p` for proportions, `xmr` otherwise; `null`
with `control_unavailable` (`short_baseline` when < 14 baseline days have
data, or `degenerate_baseline`).

**`evals.compare`** `GET /api/evals/compare` (`metric`; either `a_window` +
`b_window` (or `a_from_ms/a_to_ms/b_from_ms/b_to_ms`), or `window` + `dim` +
`a` + `b` stratum values; filters):
`{schema:"matrix.evals.compare/v1", resolved_query, a:{estimate, ci,
n_units, n_events}, b:{…}, difference:{estimate, ci}, relative:{estimate,
ci}, shared_units, observational:true}`. Both sides must resolve to the same
tier class; a side answered from `daily` yields `difference.ci: null`,
reason `session_tier_not_covered`.

**`evals.drilldown`** `GET /api/evals/drilldown` (`metric`, `dim` (a
declared stratum), `window`, filters, `cursor`, `limit` ≤ 50 default 20):
rows `{value, estimate, ci, shrunk, shrunk_unavailable, n_units, n_events,
excess_share}` sorted by `excess_share` desc (nulls last), then `n_events`
desc, then value. `shrunk` from `eb_beta_binomial` (proportions) or
`eb_normal` (ratios and means, strata with a CI only); quantile metrics have
`shrunk: null`. `excess_share` (ratio/proportion only; `null` for quantile,
`mean_per_unit` and `neutral` direction): for `lower_is_better`,
`max(0, num_s − R·den_s)` divided by the sum of positive excesses; mirrored
(`max(0, R·den_s − num_s)`) for `higher_is_better`; all `null` when the sum
is 0.

**`evals.exemplars`** `GET /api/evals/exemplars` (`metric`, `window` ≤ 90 d,
`side=numerator|denominator` default numerator — `denominator` is rejected
with 400 for `quantile` and `mean_per_unit`; optional `dim`+`value`;
filters; `cursor`; `limit` ≤ 20): sampling population = the newest 20,000
raw facts of the side's family in the window (via the `(family,
observed_at_ms)` index) matching the term, population, filters **and the
principal's session visibility**; sessions are ordered by
`sha256(registry_digest|metric|session_id|created)`. Response `{sessions:
[{session_id, session_created_at_ms, events, first_at_ms, last_at_ms}],
sampling: {population: "newest_facts", limit: 20000, scanned, truncated},
next_cursor}`. Identifiers only; no content.

**`evals.health`** (extended, schema stays `matrix.evals.health/v1`,
additive fields): `rollups:{complete_through_ms, dirty_hours,
session_daily:{covered:[{family, from_day_ms, to_day_ms}], pending_days,
late_facts, excluded_facts}}`, `registry:{digest, packs, rejected}`,
`schemas:[{family, schema_version}]`, `lanes_24h:[{lane, family|null,
emitted, dropped, lag_ms_p95}]`.

### 6. Evals workspace (Web)

**Placement.** Desktop: singleton workspace tab kind `evals` beside
`draft:<id>` (`workspaceTabs.ts`, plus tab item building, selection,
existence and pruning in `useAppDesktopTabs.tsx`), opened from a
command-palette action "Open Evals", a link in Settings › Observability &
Performance, and the deep link `?evals=<base64url JSON state>` (parsed at
boot, then removed from the URL like existing deep-link handlers). Mobile:
new `MobileSettingsSection` member `evals` with its route rendering the same
view single-column. Hidden when `evals.health.mode` is `off`. The view is
`React.lazy` in its own `manualChunks` entry; no new npm dependency.

**Code layout** (`web/src/evals/`, four-layer rule enforced by
`tools/check-ui-boundaries.ts`): `api/evalsApi.ts` (Layer 0, typed
responses mirroring §5), `useEvalsWorkspace.ts` controller hook, pure views
`EvalsWorkspace.tsx`, `ScorecardSection.tsx`, `MetricExplorerSection.tsx`,
`DataHealthSection.tsx`, chart primitives `charts/{TimeSeriesBand,
SmallMultiples, HistogramEcdf, ParetoBars, ControlChart, Sparkline}.tsx`
(SVG, theme tokens, keyboard-focusable points with tooltips, each with an
accessible table fallback), `csv.ts` (RFC 4180), `deepLink.ts`.

**Sections (E1).**

1. *Scorecard* — from `evals.overview`: per domain, rows of metric, estimate,
   95% CI (or the `ci_unavailable` reason), n units/events, Δ vs previous
   (absolute and relative with CI; neutral styling — no red/amber/green
   verdicts), tier, coverage, freshness (`complete_through_ms` age),
   lifecycle badge, sparkline with release ticks. Window and filter pills.
   Row click opens the explorer.
2. *Metric explorer* — from `evals.metric`/`compare`/`drilldown`/`exemplars`:
   time series with CI band and release annotations; `by` small multiples
   (shared y-scale toggle); histogram/ECDF for quantile metrics; control
   chart; drilldown Pareto with raw vs shrunk; compare panel (two windows or
   two strata); exemplar session list linking to sessions.
3. *Data health* — from `evals.health`: lanes (emitted/dropped/lag),
   projector cursors and errors, rollup completeness, session-tier coverage
   and backfill progress, late and excluded facts, registry packs and
   rejections, family schema versions, facts per family 24 h.

**Every chart and table** exposes: a "Query" disclosure with the
`resolved_query` JSON, n, `as_of_ms`; "Copy link" (deep link); "Copy MCP
read" (`matrix.control.read('evals.<name>', {query:{…}})` snippet); tables
export CSV. Observational outputs carry an "observational" label;
`aligned` windows show the expanded bounds. The workspace has no mutating
controls.

**Storybook.** Stories for every chart primitive and section with fixtures
derived from §5 schemas (`storybook/src/stories/Products/Evals*`), mock
endpoints in `mockCowboyServer.ts`, a11y addon clean, `play()` on Scorecard
row → explorer. Browser conformance fixture
`web/src/evals/fixtures/EvalsWorkspaceBrowserConformance.tsx` in light and
dark, including null-CI, partial-bucket and `omitted` cases.

## Tasks (delegation plan)

Executors work in their own worktrees from the stated base, run the
verification, commit and report; they do not deploy. Store tests use the
shared-contract pattern (`req-6d2w4e`). Files over a limit in
`tools/structure-baseline.json` must not grow. Each task updates
`tools/session-mutation-inventory.json` for its own new call sites.

```text
id: t1
goal: cowboy-evals-stats crate with moved routines, new estimators, Python oracle and the evals-stats-oracle gate.
owns: components/evals-stats/**, Cargo.toml (members, workspace deps), Cargo.lock,
  components/store/Cargo.toml, components/store/src/store/experiments/{stats.rs,experiments.rs re-exports} (move only),
  tools/evals-oracle/**, flake.nix (dev-shell python3.withPackages and the new crate's manifest/sources in every filtered source tree),
  justfile (rust_test_args, evals-stats-oracle, check-gate step), tools/check-module-layers.ts (CRATES), tools/module-edges-baseline.json
depends_on: []
context: this spec §1; components/store/src/store/experiments/stats.rs; tests.rs:133-151; flake.nix:259,367; justfile:1073
decided: everything in §1
verify: nix develop -c just evals-stats-oracle && nix develop -c just release-sources-check && nix develop -c just check (exit 0)
tests: components/evals-stats oracle vectors (all estimators, cases listed in §1); existing all_twenty_decision_rule_insitu_v1_spec_vectors_pass unchanged
stop_only_if: a reference value disagrees with a formula in §1 while the Rust and Python implementations agree with each other
executor: codex/sol-6-2-max — numerics and an independent reference
```

```text
id: t2
goal: eval_metric_pack plugin kind with schema-9 release envelope, payload types, semantic validation, runtime registry with activation-change swap, three first-party packs with generator and evals-registry-check, evals.registry read.
owns: components/plugin-sdk/** (kind, payload, validation, compatibility, release schema 9, pack dispatch), components/plugin-contract/schema.json,
  components/provider-ui/src/pluginKinds.ts, components/provider-ui/validate-packages.ts, src/plugin_catalog.rs, src/plugin_activation.rs,
  components/store/src/plugin_operation/installation.rs, components/server-runtime/src/server/upgrade_api.rs,
  components/wire/src/machine_protocol/plugin_install.rs, tools/publish-plugin-release.ts, tools/check-plugin-components_test.ts, site/build.ts (if it lists kinds),
  components/store/src/store/eval_facts/metric_registry.rs (+ mod.rs registration line),
  components/server-runtime/src/server/evals/{registry.rs,registry_read.rs} (+ mod.rs lines; startup build and Catalog activation-change hook),
  evals/registry/**, evals/packs/**, plugins/evals-cache/**, plugins/evals-tools/**, plugins/evals-mcp/**,
  tools/generate-eval-packs.ts, justfile (evals-registry-check + check-gate step),
  route/auth/catalog/coverage lines for evals.registry only, docs/evals.md (registry and definition-difference section only)
depends_on: []
context: this spec §3, §5 evals.registry; authentication_provider special cases; plugin_catalog.rs:413,891; publish-plugin-release.ts:53
decided: §3 in full
verify: nix develop -c just evals-registry-check && nix develop -c just plugin-check && nix develop -c just check (exit 0)
tests: first_party_eval_packs_validate; invalid_pack_terms_are_refused (unknown family, non-rollup dim, value outside vocabulary, non-histogram or multi-measure quantile,
  proportion implication/subset violations, stratum missing on one term); startup excludes an invalid active pack and reports it;
  publication alone leaves the registry unchanged; activation swaps atomically; registry_digest stable under reordering;
  a schema-9 envelope is skipped by the predecessor envelope filter; evals.registry shape, paging and permission
stop_only_if: the plugin activation path cannot carry a Controller-only declarative kind without changing authentication_provider behaviour
executor: codex/sol-6-2-max — new plugin kind across many contract surfaces
```

```text
id: t3
goal: Session-daily rollup grain with sealing, bounded maintenance, backfill/reconciliation, retention, snapshot tier reads and parameterized analytical windows.
owns: migrations/0128_eval_session_rollups.sql, migrations/evals_sqlite/0002_eval_session_rollups.sql,
  components/store/src/store/eval_facts/{rollups.rs,retention.rs,session_rollups.rs (new),tier_reads.rs (new),tests.rs} (+ mod.rs lines),
  components/store/src/store/copy.rs (EVAL_LEDGER_TABLES), src/migration_policy.rs (both checksum lists and parity),
  components/server-runtime/src/server/evals/maintenance.rs, components/server-runtime/src/server.rs (retention call only),
  src/analytical_query.rs (TimeRangeLimits through validation, resolve_pinned and trend_bucket_ms) and its existing callers (pass current constants)
depends_on: []
context: this spec §2, §4 (tiers, routing, windows, snapshot reads); rollups.rs; retention.rs; maintenance.rs; analytical_query.rs:123,188; eval_sources/context.rs:40
decided: §2 and the tier/window/snapshot rules of §4
verify: nix develop -c just check (exit 0)
tests: session_daily_rollups_match_raw_fold; facts lacking created_at are excluded and counted; recompute idempotent; sealed days never recomputed and late facts counted;
  raw retention cutoff is day-aligned; reconciliation re-materializes a day whose raw count changed (rollback simulation); per-tick row/time bounds respected with concurrent capture writes (SQLite);
  coverage ranges; keyset paging inside one snapshot is stable while a day is replaced; complete_through_ms with dirty hours;
  copy contract and both migration checksum lists/parity; analytical_query existing tests unchanged plus 85 d and 365 d windows
stop_only_if: one (family, day) unit cannot be folded and written within the per-tick bounds on a 50k-fact day fixture in SQLite
executor: codex/sol-6-2-max — two backends, migrations, sealing and copy contract
```

```text
id: t4
goal: Query engine and evals.overview, evals.metric, evals.compare, evals.drilldown, evals.exemplars, extended evals.health.
owns: components/server-runtime/Cargo.toml (cowboy-evals-stats dependency), Cargo.lock,
  components/server-runtime/src/server/evals/query/**, components/server-runtime/src/server/evals/{overview.rs,metric.rs,compare.rs,drilldown.rs,exemplars.rs,health.rs} (+ mod.rs lines),
  components/server-routes/src/lib.rs, components/server-auth/src/server/http_policy.rs, components/server-runtime/src/agent_api/control.rs,
  components/server-agent-api/src/server/agent_api/control.rs and control_tests.rs, contracts/agent-api-coverage.json,
  components/store/src/store/eval_facts/exemplars.rs (new raw read with visibility predicate, + mod.rs line), docs/evals.md (reads section), docs/agent-api.md (evals reads note)
depends_on: [t1, t2, t3]
context: this spec §4, §5; health.rs; product_auth.rs:151; observability_overview.rs:1197-1312 (admission)
decided: §4 and §5 in full
verify: nix develop -c just check (exit 0)
tests: evals_reads_are_mode_gated_and_echo_resolved_query; per-read shape tests; tiers_without_units_return_no_interval (partial coverage → whole window daily);
  budget_exhaustion_returns_partial_results (truncated metric has null estimate); shared family scan counted once; 429 admission and in-flight coalescing;
  population intersection (session_origin=all cannot admit automation); insufficient_units; boundary proportions; difference with overlapping sessions equals engine output;
  drilldown cursor rejects a changed registry digest or watermark; compact responses ≤ 10 KiB serialized with omitted counts;
  exemplars hide other owners' sessions from a product Operator and are deterministic; denominator side rejected for quantiles;
  overview on a 7-day 100k-fact SQLite fixture under 1.5 s (ignored-by-default perf test plus a debug-size smoke)
stop_only_if: a §5 shape cannot be produced from §2 tiers without raw-fact scans beyond exemplars and release markers
executor: codex/sol-6-2-max — statistical correctness on the read path, budgets and visibility
```

```text
id: t5
goal: Evals workspace (Scorecard, Metric explorer, Data health) with chart primitives, deep links, CSV, Storybook and browser conformance.
owns: web/src/evals/**, web/src/desktop/workspaceTabs.ts (evals kind), web/src/app/useAppDesktopTabs.tsx (evals item building, selection, existence, pruning),
  the desktop tab renderer switch, command palette registration, web/src/settings/v4/OperationalSections.tsx (link only),
  the MobileSettingsSection union and web/src/settings/MobileSettingsRoutesView.tsx (evals route),
  web/vite.config.ts (manualChunks entry), storybook/src/stories/Products/Evals*, storybook/src/runtime/mockCowboyServer.ts (evals endpoints),
  web/perf-waivers.json only if unavoidable (report it)
depends_on: [] (builds against §5 fixtures; integration check after t4)
context: this spec §5 (shapes), §6; web/AGENTS.md; docs/design-primitives.md §4-5; observability/ dashboard and InlineSparkline
decided: §6 in full
verify: nix develop -c just test-web && nix develop -c just build-web && nix develop -c just structure-check && (cd storybook && npm run build-storybook -- -o "$(mktemp -d -p "$TMPDIR")") (exit 0)
tests: csv.ts RFC 4180 quoting; deepLink round-trip; controller hook maps 409 evals_off to hidden and 429 to retry; evals tab survives pruning and restores selection;
  chart scales with null CIs, partial buckets and omitted counts; browser conformance light/dark
stop_only_if: the desktop workspace tab model cannot host a non-session, non-draft singleton without changing session tab semantics
executor: claude/opus-high — UI composition and accessible SVG charts
```

Waves: **W1** t1, t2, t3, t5 in parallel from `main` → planner integrates
t1, t2, t3 → **W2** t4 from the integrated commit → planner merges t4 and t5,
runs `nix develop -c just check`, verifies the Web workspace against a live
dev Controller through `workshop route`.

**Deployment.** Controller release → confirm session-tier backfill
progresses in `evals.health` → publish + sign the three packs (schema 9) →
predecessor safety is proven by t2's envelope-filter test, and Workshop's
current Controller must stay healthy after publication → admin activation
of the three packs → Web release.

## Migration / Compatibility

- Additive migrations (PG `0128`, `evals_sqlite/0002`); predecessors ignore
  the new tables. Rollback leaves them in place; on roll-forward,
  reconciliation re-materializes days the predecessor changed.
- Raw-fact retention cutoff becomes day-aligned (keeps up to one extra day
  of raw facts).
- `stats.rs` move is source-compatible through re-exports; experiment
  verdicts are unchanged (vectors unchanged).
- `analytical_query` callers keep their current limits.
- New plugin kind uses release envelope schema 9; predecessor Controllers
  skip such envelopes, and Machines never receive the kind.
- `evals.health` changes are additive within `v1`.
- Deviations from the umbrella recorded here: CUPED toggle moves to E4;
  first-party packs are generated JSON rather than a generated Rust table
  (same `just evals-registry-check` guarantee); metric packs are allowed in
  `monitor`; evals aggregate reads are installation-scoped; first-party MCP
  metrics are new definitions rather than legacy parity.

## Delta

### ADDED req-e1stat: Evals estimators live in a leaf crate and match an independent oracle

Every Evals estimator lives in `cowboy-evals-stats`, which depends on no
store or server crate, and is checked against committed vectors generated by
an independent Python reference within declared tolerances; degenerate
inputs yield a null estimate or interval with a reason, and responses echo
the engine version.

- Verified-by: manual:planned for E1 — test:components/evals-stats/src/oracle.rs::oracle_vectors_match_reference

### ADDED req-e1pack: Metric packs are declarative, validated against fact families and pinned by digest

Metrics come only from active `eval_metric_pack` generations, namespaced
`<plugin>/<metric>`; a pack whose terms reference unknown families,
measures, dimensions that are not for metrics, out-of-vocabulary values
or ill-formed proportions is refused at activation and excluded at startup; publication
alone never changes the active registry; reads echo the registry digest and
the contributing pack generations.

- Verified-by: manual:planned for E1 — test:components/store/src/store/eval_facts/metric_registry.rs::invalid_pack_terms_are_refused
- Verified-by: manual:planned for E1 — test:components/store/src/store/eval_facts/metric_registry.rs::first_party_eval_packs_validate

### ADDED req-e1cstr: Evals intervals are clustered by session incarnation

Every Evals interval is computed from per-session-incarnation aggregates of
the facts in the whole window. A session that is active in several buckets
is one unit of the window. When there is no interval the read returns a point
estimate with `ci: null` and a reason, never an unclustered or partial-window
interval.

- Verified-by: test:components/server-runtime/src/server/evals/query/tests.rs::overlapping_windows_share_their_buckets_and_their_sessions

### ADDED req-e1read: Evals reads follow the analytical contract with bounded windows

Evals reads are mode-gated, echo a resolved query with alignment, registry
digest, engine version and completeness watermark, enforce the analytical
deadline, point budget and reader admission, bound their windows, and return
exemplars only for sessions the caller may see.

- Verified-by: test:components/server-agent-api/src/server/agent_api/control_tests.rs::evals_reads_are_mode_gated_and_echo_resolved_query
- Verified-by: test:components/server-runtime/src/server/evals/query/tests.rs::a_spent_budget_gives_no_estimate_and_says_so

### ADDED req-e1gwsp: The Evals workspace is read-only and exposes each chart's query

The Evals workspace has no mutating controls; every chart and table shows
its resolved query, sample sizes and a deep link, tables export CSV, and
observational outputs are labeled.

- Verified-by: manual:planned for E1 — test:web/src/evals/fixtures/EvalsWorkspaceBrowserConformance.tsx

## Verification

- Verified-by: manual:After Controller + Web deploy and pack activation on Workshop, evals.overview (7d) p95 latency over 20 calls is under 1.5 s with no budget exhaustion, the three packs appear in evals.registry with no rejections, `vela.readable` is true in evals.health, and the workspace renders all three sections; recorded in the close commit.
