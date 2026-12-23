// Synthetic Evals responses shaped exactly like spec chg-7c77sv §5. Shared by
// unit tests, Storybook (mock endpoints) and browser conformance. Includes
// null-CI estimates, a partial trailing bucket and omitted counts on purpose.
import type {
  EvalsCompare,
  EvalsDrilldown,
  EvalsExemplars,
  EvalsHealth,
  EvalsMetricDecl,
  EvalsMetricResponse,
  EvalsOverview,
  EvalsOverviewMetric,
  EvalsResolvedQuery,
  EvalsSeries,
  EvalsSeriesPoint,
} from "../api/evalsApi";

export const EVALS_FIXTURE_NOW = Date.UTC(2026, 11, 12, 15, 0, 0);
const DAY = 86_400_000;
const HOUR = 3_600_000;
const TODAY = Math.floor(EVALS_FIXTURE_NOW / DAY) * DAY;
const COMPLETE_THROUGH = EVALS_FIXTURE_NOW - 40 * 60_000;
const PACKS = [
  { id: "evals-cache", version: "1.0.0", generation_digest: `sha256:${"a1".repeat(32)}` },
  { id: "evals-tools", version: "1.0.0", generation_digest: `sha256:${"b2".repeat(32)}` },
  { id: "evals-mcp", version: "1.0.0", generation_digest: `sha256:${"c3".repeat(32)}` },
];

function days(window: string | null, fallback: number): number {
  const match = /^(\d+)d$/.exec(window ?? "");
  return match ? Math.min(365, Number(match[1])) : fallback;
}

export function fixtureResolvedQuery(
  window: string,
  extra: Record<string, unknown> = {},
): EvalsResolvedQuery {
  const n = days(window, 7);
  const to = TODAY + DAY;
  return {
    window: {
      from_ms: to - n * DAY,
      to_ms: to,
      duration_ms: n * DAY,
      bucket_ms: DAY,
      source: "window",
      window,
      canonical: window,
      aligned: true,
      partial: true,
    },
    filters: {},
    detail: "full",
    registry_digest: `sha256:${"d4".repeat(32)}`,
    engine_version: "evals-stats/1.0.0",
    packs: PACKS,
    as_of_ms: EVALS_FIXTURE_NOW,
    complete_through_ms: COMPLETE_THROUGH,
    ...extra,
  };
}

const STRATA = ["provider", "model", "execution_mode"] as const;

export const FIXTURE_DECLS: Record<string, EvalsMetricDecl> = {
  "evals-cache/cache_hit_ratio": {
    id: "evals-cache/cache_hit_ratio",
    version: 1,
    title: "Cache hit ratio",
    description: "Share of input tokens read from the prompt cache.",
    domain: "cache",
    role: "driver",
    statistic: "proportion",
    unit: "ratio",
    direction: "higher_is_better",
    strata: STRATA,
    min_units: 30,
    lifecycle: "active",
    owner: "matrix",
    pack: "evals-cache",
    numerator: { family: "turn", sum: ["cache_read"] },
    denominator: { family: "turn", sum: ["cache_read", "cache_write", "uncached_input"] },
  },
  "evals-cache/cold_wake_rate": {
    id: "evals-cache/cold_wake_rate",
    version: 1,
    title: "Cold wake rate",
    domain: "cache",
    role: "driver",
    statistic: "proportion",
    unit: "ratio",
    direction: "lower_is_better",
    strata: STRATA,
    min_units: 30,
    lifecycle: "active",
    pack: "evals-cache",
  },
  "evals-cache/cache_write_per_turn": {
    id: "evals-cache/cache_write_per_turn",
    version: 1,
    title: "Cache write per turn",
    domain: "cache",
    role: "diagnostic",
    statistic: "ratio",
    unit: "tokens",
    direction: "lower_is_better",
    strata: STRATA,
    min_units: 30,
    lifecycle: "incubating",
    pack: "evals-cache",
  },
  "evals-tools/tool_error_rate": {
    id: "evals-tools/tool_error_rate",
    version: 1,
    title: "Tool error rate",
    domain: "tools",
    role: "driver",
    statistic: "proportion",
    unit: "ratio",
    direction: "lower_is_better",
    strata: [...STRATA, "tool_origin", "tool_kind"],
    min_units: 30,
    lifecycle: "active",
    pack: "evals-tools",
  },
  "evals-tools/tool_latency_p95": {
    id: "evals-tools/tool_latency_p95",
    version: 1,
    title: "Tool latency p95",
    domain: "tools",
    role: "guardrail",
    statistic: "quantile",
    quantile: 0.95,
    unit: "ms",
    direction: "lower_is_better",
    strata: STRATA,
    min_units: 30,
    lifecycle: "active",
    pack: "evals-tools",
    numerator: { family: "tool_call", sum: ["duration_ms"] },
    denominator: null,
  },
  "evals-mcp/mcp_error_rate": {
    id: "evals-mcp/mcp_error_rate",
    version: 1,
    title: "MCP error rate",
    domain: "mcp",
    role: "driver",
    statistic: "proportion",
    unit: "ratio",
    direction: "lower_is_better",
    strata: STRATA,
    min_units: 30,
    lifecycle: "active",
    pack: "evals-mcp",
  },
};

function wave(seed: number, index: number, base: number, amplitude: number): number {
  return (
    base + amplitude * Math.sin(seed + index * 0.7) + amplitude * 0.3 * Math.cos(seed * 3 + index)
  );
}

function sparkline(seed: number, base: number, amplitude: number) {
  const start = TODAY - 11 * DAY;
  return Array.from({ length: 12 }, (_, index) => ({
    bucket_start_ms: start + index * DAY,
    estimate: index === 4 && seed > 3 ? null : wave(seed, index, base, amplitude),
    partial: index === 11,
  }));
}

function coverage(lag: number | null) {
  return {
    projector_lag_ms: lag,
    capture_drop_rate: 0,
    capture_scope: "installation",
    excluded_facts: 3,
  };
}

function overviewMetric(
  id: string,
  estimate: number,
  half: number,
  options: Partial<EvalsOverviewMetric> = {},
): EvalsOverviewMetric {
  const decl = FIXTURE_DECLS[id]!;
  const seed = id.length % 7;
  return {
    metric: id,
    title: decl.title,
    version: decl.version,
    role: decl.role,
    unit: decl.unit,
    direction: decl.direction,
    lifecycle: decl.lifecycle,
    estimate,
    ci: [estimate - half, estimate + half],
    ci_method: "delta_logit",
    ci_unavailable: null,
    n_units: 812,
    n_events: 9120,
    excluded: { no_session_identity: 0, measure_absent: 0 },
    delta: {
      previous: { from_ms: TODAY - 13 * DAY, to_ms: TODAY - 6 * DAY },
      estimate: half * 0.8,
      ci: [-half * 0.4, half * 2],
      observational: true,
      relative: {
        estimate: (half * 0.8) / estimate,
        ci: [(-half * 0.4) / estimate, (half * 2) / estimate],
      },
    },
    coverage: coverage(1200),
    sparkline: sparkline(seed, estimate, half * 2),
    ...options,
  };
}

export function overviewFixture(
  window = "7d",
  mode: "complete" | "omitted" = "complete",
): EvalsOverview {
  const overview: EvalsOverview = {
    schema: "matrix.evals.overview/v1",
    resolved_query: fixtureResolvedQuery(window),
    domains: [
      {
        domain: "cache",
        metrics: [
          overviewMetric("evals-cache/cache_hit_ratio", 0.91, 0.01),
          overviewMetric("evals-cache/cold_wake_rate", 0.072, 0.006),
          overviewMetric("evals-cache/cache_write_per_turn", 2140, 160, {
            ci: null,
            ci_method: null,
            ci_unavailable: "budget_exhausted",
            delta: null,
            delta_unavailable: "budget_exhausted",
          }),
        ],
      },
      {
        domain: "tools",
        metrics: [
          overviewMetric("evals-tools/tool_error_rate", 0.043, 0.004),
          overviewMetric("evals-tools/tool_latency_p95", 4200, 310, {
            ci_method: "cluster_bootstrap",
            n_units: 22,
            ci: null,
            ci_unavailable: "insufficient_units",
          }),
        ],
      },
      {
        domain: "mcp",
        metrics: [
          overviewMetric("evals-mcp/mcp_error_rate", 0.018, 0.003, { coverage: coverage(null) }),
        ],
      },
    ],
    release_markers: [
      { at_ms: TODAY - 2 * DAY + 9 * HOUR, component: "controller", change: "version" },
      { at_ms: TODAY - 6 * DAY, component: "web", change: "version" },
    ],
    omitted: {},
    budget: { points: 18_244, exhausted: [] },
  };
  if (mode === "omitted") {
    overview.domains[2]!.metrics = [];
    overview.omitted = { metrics: 1, release_markers: 3 };
  }
  return overview;
}

function seriesPoints(
  seed: number,
  base: number,
  half: number,
  count: number,
  step: number,
): EvalsSeriesPoint[] {
  const start = TODAY + DAY - count * step;
  return Array.from({ length: count }, (_, index) => {
    const estimate = wave(seed, index, base, half * 1.6);
    const partial = index === count - 1;
    const noCi = index === Math.floor(count / 3);
    return {
      bucket_start_ms: start + index * step,
      estimate,
      ci: noCi
        ? null
        : [estimate - half * (partial ? 2.4 : 1), estimate + half * (partial ? 2.4 : 1)],
      ci_unavailable: noCi ? "insufficient_units" : null,
      n_units: noCi ? 14 : partial ? 41 : 120 + ((index * 37) % 60),
      partial,
    };
  });
}

export function metricFixture(params: URLSearchParams): EvalsMetricResponse {
  const id = params.get("metric") ?? "evals-cache/cache_hit_ratio";
  const decl = FIXTURE_DECLS[id] ?? FIXTURE_DECLS["evals-cache/cache_hit_ratio"]!;
  const window = params.get("window") ?? "28d";
  const n = days(window, 28);
  const hourly =
    params.get("granularity") === "hour" || (params.get("granularity") !== "day" && n <= 3);
  const count = hourly ? n * 24 : n;
  const step = hourly ? HOUR : DAY;
  const quantile = decl.statistic === "quantile";
  const base = quantile ? 4200 : decl.unit === "tokens" ? 2140 : 0.5 * (decl.id.length % 3) + 0.08;
  const half = base * 0.04;
  const by = params.get("by");
  const series: EvalsSeries[] = by
    ? ["claude-code", "codex", "deepseek", "other"].map((stratum, index) => ({
        stratum,
        points: seriesPoints(index + 1, base * (1 + index * 0.15), half * (1 + index), count, step),
      }))
    : [{ stratum: null, points: seriesPoints(2, base, half, count, step) }];
  const daily = series[0]!.points;
  return {
    schema: "matrix.evals.metric/v1",
    resolved_query: fixtureResolvedQuery(window, {
      granularity: hourly ? "hour" : "day",
      ...(by ? { by } : {}),
    }),
    metric: decl,
    summary: {
      estimate: base,
      ci: [base - half, base + half],
      ci_method: "delta_logit",
      ci_unavailable: null,
      n_units: 812,
      n_events: 9120,
      excluded: { no_session_identity: 2, measure_absent: 0 },
    },
    series,
    distribution: quantile
      ? {
          measure: "duration_ms",
          resolution: "log2",
          buckets: Array.from({ length: 12 }, (_, index) => ({
            lower: index === 0 ? 0 : 2 ** (index + 5),
            upper: 2 ** (index + 6),
            count: Math.round(900 * Math.exp(-((index - 6) ** 2) / 6)),
          })),
          ecdf: Array.from({ length: 12 }, (_, index) => ({
            upper: 2 ** (index + 6),
            p: Math.min(1, 1 / (1 + Math.exp(-(index - 6) * 0.9))),
          })),
        }
      : null,
    control: hourly
      ? null
      : {
          method: decl.statistic === "proportion" ? "laney_p" : "xmr",
          baseline: { from_ms: TODAY - (n + 28) * DAY, to_ms: TODAY - n * DAY },
          center: base,
          points: daily.map((point, index) => ({
            bucket_start_ms: point.bucket_start_ms,
            lcl: base - half * 3,
            ucl: base + half * 3,
            signal: index === n - 4,
          })),
          observational: true,
        },
    control_unavailable: hourly ? "short_baseline" : null,
    release_markers: overviewFixture().release_markers,
    omitted: by ? { strata: 3 } : {},
    budget: { points: 9_400, exhausted: [] },
  };
}

export function compareFixture(params: URLSearchParams): EvalsCompare {
  const strata = params.has("dim");
  return {
    schema: "matrix.evals.compare/v1",
    resolved_query: fixtureResolvedQuery(params.get("window") ?? params.get("a_window") ?? "7d", {
      a: strata ? params.get("a") : params.get("a_window"),
      b: strata ? params.get("b") : params.get("b_window"),
    }),
    a: { estimate: 0.912, ci: [0.902, 0.921], n_units: 420, n_events: 4800 },
    b: { estimate: 0.887, ci: [0.871, 0.902], n_units: 391, n_events: 4320 },
    difference: { estimate: 0.025, ci: [0.007, 0.043] },
    relative: { estimate: 0.028, ci: [0.008, 0.049] },
    shared_units: strata ? 0 : 61,
    observational: true,
  };
}

export function drilldownFixture(params: URLSearchParams): EvalsDrilldown {
  const dim = params.get("dim") ?? "provider";
  const values =
    dim === "model"
      ? ["opus-5.5", "sol-6.2", "sonnet-5.5", "deepseek-v4", "haiku-5.5"]
      : ["claude-code", "codex", "deepseek", "grok"];
  return {
    schema: "matrix.evals.drilldown/v1",
    resolved_query: fixtureResolvedQuery(params.get("window") ?? "28d", { dim }),
    rows: values.map((value, index) => ({
      value,
      estimate: 0.12 - index * 0.025,
      ci: index === values.length - 1 ? null : [0.1 - index * 0.025, 0.14 - index * 0.022],
      shrunk: index === values.length - 1 ? null : 0.115 - index * 0.022,
      shrunk_unavailable: index === values.length - 1 ? "insufficient_units" : null,
      n_units: 300 - index * 70,
      n_events: 4000 - index * 900,
      excess_share: index < 2 ? [0.71, 0.29][index]! : null,
    })),
    next_cursor: null,
  };
}

export function exemplarsFixture(params: URLSearchParams): EvalsExemplars {
  return {
    schema: "matrix.evals.exemplars/v1",
    resolved_query: fixtureResolvedQuery(params.get("window") ?? "28d"),
    sessions: ["sess-k9m2p4vt", "sess-7h3q8w2n", "sess-b4x6c1rz"].map((session_id, index) => ({
      session_id,
      session_created_at_ms: TODAY - (index + 2) * DAY,
      events: 14 - index * 4,
      first_at_ms: TODAY - (index + 2) * DAY + HOUR,
      last_at_ms: TODAY - (index + 1) * DAY,
    })),
    sampling: { population: "matching_facts", scanned: 6_210 },
    next_cursor: null,
  };
}

export function healthFixture(mode: "monitor" | "off" = "monitor"): EvalsHealth {
  return {
    schema: "matrix.evals.health/v1",
    resolved_query: {},
    mode,
    ledger: { backend: "sqlite", rows: 421_380, bytes: 196_083_712 },
    capture: { emitted_total: 1_204_211, dropped_total: 0, emitted_24h: 18_220, dropped_24h: 0 },
    projectors: [
      { family: "turn", cursor_age_ms: 1_200, rows_projected: 210_442, last_error_code: null },
      { family: "tool_call", cursor_age_ms: 3_400, rows_projected: 160_032, last_error_code: null },
      {
        family: "mcp_call",
        cursor_age_ms: 92_000,
        rows_projected: 48_210,
        last_error_code: "source_decode",
      },
    ],
    facts_24h: [
      { family: "turn", rows: 8_210 },
      { family: "tool_call", rows: 7_402 },
      { family: "mcp_call", rows: 2_108 },
      { family: "cache_event", rows: 500 },
    ],
    vela: {
      configured: true,
      readable: true,
      error: null,
      complete_through_ms: COMPLETE_THROUGH,
      unsent_facts: 12,
      oldest_unsent_age_ms: 1_800,
    },
    registry: {
      digest: `sha256:${"d4".repeat(32)}`,
      packs: PACKS,
      rejected: [{ id: "evals-legacy", version: "0.9.0", error: "unknown family: legacy_call" }],
    },
    schemas: [
      { family: "turn", schema_version: 2 },
      { family: "tool_call", schema_version: 1 },
      { family: "mcp_call", schema_version: 1 },
      { family: "cache_event", schema_version: 1 },
    ],
    lanes_24h: [
      { lane: "capture", family: null, emitted: 18_220, dropped: 0, lag_ms_p95: 40 },
      { lane: "projector", family: "turn", emitted: 8_210, dropped: 0, lag_ms_p95: 1_900 },
      { lane: "projector", family: "tool_call", emitted: 7_402, dropped: 0, lag_ms_p95: 2_400 },
    ],
  };
}

export function registryFixture() {
  return {
    schema: "matrix.evals.registry/v1",
    resolved_query: fixtureResolvedQuery("7d"),
    packs: PACKS,
    metrics: Object.values(FIXTURE_DECLS),
    rejected: [],
    strata: {
      provider: "token",
      model: "token",
      execution_mode: ["native", "sandboxed"],
      session_origin: ["interactive", "managed_child", "automation"],
    },
    next_cursor: null,
  };
}

export interface FixtureAnswer {
  status: number;
  body: unknown;
  headers?: Record<string, string>;
}

export interface EvalsFixtureOptions {
  mode?: "monitor" | "off";
  omitted?: boolean;
}

/** One synthetic Controller for every Evals read. */
export function evalsFixtureAnswer(
  path: string,
  params: URLSearchParams,
  options: EvalsFixtureOptions = {},
): FixtureAnswer | null {
  if (!path.startsWith("/api/evals/")) return null;
  const name = path.slice("/api/evals/".length);
  if (name === "health") return { status: 200, body: healthFixture(options.mode ?? "monitor") };
  if (options.mode === "off") return { status: 409, body: { error: "evals_off" } };
  switch (name) {
    case "registry":
      return { status: 200, body: registryFixture() };
    case "overview":
      return {
        status: 200,
        body: overviewFixture(
          params.get("window") ?? "7d",
          options.omitted ? "omitted" : "complete",
        ),
      };
    case "metric":
      return { status: 200, body: metricFixture(params) };
    case "compare":
      return { status: 200, body: compareFixture(params) };
    case "drilldown":
      return { status: 200, body: drilldownFixture(params) };
    case "exemplars":
      return { status: 200, body: exemplarsFixture(params) };
    default:
      return { status: 404, body: { error: "not_found" } };
  }
}
