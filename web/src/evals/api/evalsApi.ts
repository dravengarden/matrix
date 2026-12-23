// Layer 0 client for the read-only Evals reads (spec chg-7c77sv §5). Types
// mirror the Controller's response shapes; parsing checks the schema and the
// collections the workspace walks, and tolerates additive fields.
import { apiFetch, apiFetchJson } from "../../api/httpClient";
import { EVALS_FILTER_DIMS, type EvalsFilters } from "../vocabulary";

export { EVALS_FILTER_DIMS, type EvalsFilterDim, type EvalsFilters } from "../vocabulary";

export type EvalsUnit = "ratio" | "percent" | "tokens" | "ms" | "bytes" | "usd" | "count";
export type EvalsDirection = "higher_is_better" | "lower_is_better" | "neutral";
export type EvalsLifecycle = "incubating" | "active" | "deprecated" | "retired";
export type EvalsStatistic = "proportion" | "ratio" | "mean_per_unit" | "quantile";
/** `[lower, upper]` of a 95% interval, or null with a reason elsewhere. */
export type EvalsInterval = readonly [number, number] | null;

export interface EvalsResolvedWindow {
  from_ms: number;
  to_ms: number;
  duration_ms?: number;
  bucket_ms?: number;
  source?: string;
  window?: string;
  canonical?: string;
  /** Exact bounds expand to whole buckets; the expansion is always reported. */
  aligned?: boolean;
  partial?: boolean;
}

export interface EvalsPackRef {
  id: string;
  version: string | number;
  generation_digest: string;
}

export interface EvalsResolvedQuery {
  window?: EvalsResolvedWindow;
  filters?: Record<string, readonly string[] | string | null>;
  detail?: "compact" | "full";
  registry_digest?: string;
  engine_version?: string;
  packs?: readonly EvalsPackRef[];
  as_of_ms?: number;
  complete_through_ms?: number;
  [key: string]: unknown;
}

export interface EvalsTerm {
  family: string;
  sum?: readonly string[];
  count?: string;
  where?: Record<string, readonly string[]>;
}

export interface EvalsMetricDecl {
  id: string;
  version: number;
  title: string;
  description?: string;
  domain: string;
  role: string;
  statistic: EvalsStatistic;
  numerator?: EvalsTerm;
  denominator?: EvalsTerm | null;
  quantile?: number | null;
  unit: EvalsUnit;
  direction: EvalsDirection;
  population?: Record<string, readonly string[]>;
  strata: readonly string[];
  min_units?: number;
  lifecycle: EvalsLifecycle;
  owner?: string;
  pack?: string;
}

export interface EvalsExcluded {
  no_session_identity?: number;
  measure_absent?: number;
  [key: string]: number | undefined;
}

export interface EvalsCoverage {
  projector_lag_ms: number | null;
  capture_drop_rate: number | null;
  capture_scope: string;
  excluded_facts: number;
}

export interface EvalsSparkPoint {
  bucket_start_ms: number;
  estimate: number | null;
  partial: boolean;
}

export interface EvalsDelta {
  previous: { from_ms: number; to_ms: number };
  estimate: number | null;
  ci: EvalsInterval;
  relative: { estimate: number | null; ci: EvalsInterval } | null;
  observational: boolean;
  ci_unavailable?: string | null;
}

export interface EvalsOverviewMetric {
  metric: string;
  title?: string;
  version: number;
  role: string;
  unit: EvalsUnit;
  direction: EvalsDirection;
  lifecycle: EvalsLifecycle;
  estimate: number | null;
  ci: EvalsInterval;
  ci_method: string | null;
  ci_unavailable: string | null;
  n_units: number;
  n_events: number;
  excluded: EvalsExcluded;
  delta: EvalsDelta | null;
  delta_unavailable?: string | null;
  coverage: EvalsCoverage;
  sparkline?: readonly EvalsSparkPoint[];
}

export interface EvalsReleaseMarker {
  at_ms: number;
  component: string;
  change: string;
}

export interface EvalsBudget {
  points: number;
  exhausted: readonly string[];
}

interface EvalsEnvelope {
  resolved_query: EvalsResolvedQuery;
  omitted?: Record<string, number>;
}

export interface EvalsOverview extends EvalsEnvelope {
  schema: "matrix.evals.overview/v1";
  domains: readonly { domain: string; metrics: readonly EvalsOverviewMetric[] }[];
  release_markers: readonly EvalsReleaseMarker[];
  budget: EvalsBudget;
}

export interface EvalsSeriesPoint {
  bucket_start_ms: number;
  estimate: number | null;
  ci: EvalsInterval;
  ci_unavailable?: string | null;
  n_units: number;
  partial: boolean;
}

export interface EvalsSeries {
  stratum: string | null;
  points: readonly EvalsSeriesPoint[];
}

export interface EvalsDistribution {
  measure: string;
  resolution: string;
  buckets: readonly { lower: number; upper: number; count: number }[];
  ecdf: readonly { upper: number; p: number }[];
}

export interface EvalsControl {
  method: string;
  baseline: { from_ms: number; to_ms: number };
  center: number;
  points: readonly {
    bucket_start_ms: number;
    lcl: number;
    ucl: number;
    signal: boolean;
    value?: number | null;
  }[];
  observational: boolean;
}

export interface EvalsSummary {
  estimate: number | null;
  ci: EvalsInterval;
  ci_method: string | null;
  ci_unavailable?: string | null;
  n_units: number;
  n_events: number;
  excluded: EvalsExcluded;
}

export interface EvalsMetricResponse extends EvalsEnvelope {
  schema: "matrix.evals.metric/v1";
  metric: EvalsMetricDecl;
  summary: EvalsSummary;
  series: readonly EvalsSeries[];
  distribution?: EvalsDistribution | null;
  control?: EvalsControl | null;
  control_unavailable?: string | null;
  release_markers: readonly EvalsReleaseMarker[];
  budget?: Partial<EvalsBudget>;
}

export interface EvalsCompareSide {
  estimate: number | null;
  ci: EvalsInterval;
  n_units: number;
  n_events: number;
}

export interface EvalsCompare extends EvalsEnvelope {
  schema: "matrix.evals.compare/v1";
  a: EvalsCompareSide;
  b: EvalsCompareSide;
  difference: { estimate: number | null; ci: EvalsInterval; ci_unavailable?: string | null };
  relative: { estimate: number | null; ci: EvalsInterval } | null;
  shared_units: number;
  observational: true;
}

export interface EvalsDrilldownRow {
  value: string;
  estimate: number | null;
  ci: EvalsInterval;
  shrunk: number | null;
  shrunk_unavailable: string | null;
  n_units: number;
  n_events: number;
  excess_share: number | null;
}

export interface EvalsDrilldown extends EvalsEnvelope {
  schema?: string;
  rows: readonly EvalsDrilldownRow[];
  next_cursor: string | null;
}

export interface EvalsExemplarSession {
  session_id: string;
  session_created_at_ms: number;
  events: number;
  first_at_ms: number;
  last_at_ms: number;
}

export interface EvalsExemplars extends EvalsEnvelope {
  schema?: string;
  sessions: readonly EvalsExemplarSession[];
  sampling: { population: string; scanned: number };
  next_cursor: string | null;
}

export interface EvalsHealth {
  schema: "matrix.evals.health/v1";
  resolved_query: EvalsResolvedQuery;
  mode: "off" | "monitor" | "full" | string;
  ledger: { backend: string; rows: number; bytes: number | null };
  capture: {
    emitted_total: number;
    dropped_total: number;
    emitted_24h: number;
    dropped_24h: number;
  };
  projectors: readonly {
    family: string;
    cursor_age_ms: number;
    rows_projected: number;
    last_error_code: string | null;
  }[];
  facts_24h: readonly { family: string; rows: number }[];
  /** The store that the reads use, and the ledger facts that it still lacks. */
  vela: {
    configured: boolean;
    readable: boolean;
    error: string | null;
    complete_through_ms: number | null;
    unsent_facts: number;
    oldest_unsent_age_ms: number | null;
  };
  registry?: {
    digest: string;
    packs: readonly EvalsPackRef[];
    rejected: readonly { id: string; version: string | number; error: string }[];
  };
  schemas?: readonly { family: string; schema_version: number }[];
  lanes_24h?: readonly {
    lane: string;
    family: string | null;
    emitted: number;
    dropped: number;
    lag_ms_p95: number | null;
  }[];
}

export type EvalsReadName =
  | "registry"
  | "health"
  | "overview"
  | "metric"
  | "compare"
  | "drilldown"
  | "exemplars";

/** Every non-success answer, classified for the controller. */
export class EvalsReadError extends Error {
  constructor(
    readonly status: number,
    readonly code: string | null,
    readonly retryAfterMs: number | null,
    message: string,
  ) {
    super(message);
    this.name = "EvalsReadError";
  }
}

const record = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** §5 names no schema for drilldown and exemplars; when present it must match. */
function parse<T>(
  value: unknown,
  schema: string,
  arrays: readonly string[],
  schemaRequired = true,
): T {
  if (!record(value)) throw new Error(`Unsupported Evals response (${schema}).`);
  if (value.schema === undefined ? schemaRequired : value.schema !== schema)
    throw new Error(`Unsupported Evals response schema ${String(value.schema)}.`);
  for (const key of arrays)
    if (!Array.isArray(value[key])) throw new Error(`Incomplete Evals response: ${key}.`);
  if (value.resolved_query !== undefined && !record(value.resolved_query))
    throw new Error("Incomplete Evals response: resolved_query.");
  if (value.resolved_query === undefined) value.resolved_query = {};
  return value as T;
}

function retryAfter(header: string | null): number | null {
  if (header === null) return null;
  const seconds = Number(header);
  return Number.isFinite(seconds) && seconds >= 0 ? seconds * 1000 : null;
}

async function errorCode(response: Response): Promise<string | null> {
  try {
    const body = await apiFetchJson<unknown>(response);
    return record(body) && typeof body.error === "string" ? body.error : null;
  } catch {
    return null;
  }
}

/** Query parameters in a stable order; filters are CSV per dimension. */
export function evalsSearchParams(query: Readonly<Record<string, unknown>>): URLSearchParams {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(query)) {
    if (value === undefined || value === null || value === "") continue;
    if (key === "filters" && record(value)) {
      for (const dim of EVALS_FILTER_DIMS) {
        const values = value[dim];
        if (Array.isArray(values) && values.length > 0) params.set(dim, values.join(","));
      }
      continue;
    }
    params.set(key, Array.isArray(value) ? value.join(",") : String(value));
  }
  return params;
}

async function read(
  name: EvalsReadName,
  query: Readonly<Record<string, unknown>>,
  signal?: AbortSignal,
): Promise<unknown> {
  const params = evalsSearchParams(query);
  const suffix = params.size > 0 ? `?${params}` : "";
  const response = await apiFetch(`/api/evals/${name}${suffix}`, {
    method: "GET",
    cache: "no-store",
    routeClass: "admin",
    expectedStatuses: [409, 429],
    ...(signal === undefined ? {} : { signal }),
  });
  if (!response.ok) {
    const code = await errorCode(response);
    throw new EvalsReadError(
      response.status,
      code,
      retryAfter(response.headers.get("retry-after")),
      response.status === 403
        ? "Evals reads are available to operators only."
        : `Evals ${name} unavailable (HTTP ${response.status}${code ? ` ${code}` : ""}).`,
    );
  }
  return apiFetchJson(response);
}

export interface EvalsWindowQuery {
  window: string;
  filters?: EvalsFilters;
}

export interface EvalsRegistry extends EvalsEnvelope {
  schema: "matrix.evals.registry/v1";
  packs: readonly EvalsPackRef[];
  metrics: readonly EvalsMetricDecl[];
  rejected: readonly { id: string; version: string | number; error: string }[];
  /** Enumerated values per stratum, or "token" for open vocabularies. */
  strata: Record<string, readonly string[] | "token">;
  next_cursor: string | null;
}

export const evalsReads = {
  registry: async (signal?: AbortSignal): Promise<EvalsRegistry> =>
    parse(
      await read("registry", { limit: 50, detail: "full" }, signal),
      "matrix.evals.registry/v1",
      ["metrics"],
    ),
  health: async (signal?: AbortSignal): Promise<EvalsHealth> =>
    parse(await read("health", {}, signal), "matrix.evals.health/v1", ["projectors", "facts_24h"]),
  overview: async (query: EvalsWindowQuery, signal?: AbortSignal): Promise<EvalsOverview> =>
    parse(await read("overview", { ...overviewQuery(query) }, signal), "matrix.evals.overview/v1", [
      "domains",
      "release_markers",
    ]),
  metric: async (query: EvalsMetricQuery, signal?: AbortSignal): Promise<EvalsMetricResponse> =>
    parse(await read("metric", { ...metricQuery(query) }, signal), "matrix.evals.metric/v1", [
      "series",
      "release_markers",
    ]),
  compare: async (query: EvalsCompareQuery, signal?: AbortSignal): Promise<EvalsCompare> =>
    parse(await read("compare", { ...compareQuery(query) }, signal), "matrix.evals.compare/v1", []),
  drilldown: async (query: EvalsDrilldownQuery, signal?: AbortSignal): Promise<EvalsDrilldown> =>
    parse(
      await read("drilldown", { ...drilldownQuery(query) }, signal),
      "matrix.evals.drilldown/v1",
      ["rows"],
      false,
    ),
  exemplars: async (query: EvalsExemplarsQuery, signal?: AbortSignal): Promise<EvalsExemplars> =>
    parse(
      await read("exemplars", { ...exemplarsQuery(query) }, signal),
      "matrix.evals.exemplars/v1",
      ["sessions"],
      false,
    ),
};

export interface EvalsMetricQuery extends EvalsWindowQuery {
  metric: string;
  granularity: "auto" | "hour" | "day";
  by: string | null;
}
export type EvalsCompareQuery =
  | (EvalsWindowQuery & { metric: string; mode: "windows"; a_window: string; b_window: string })
  | (EvalsWindowQuery & { metric: string; mode: "strata"; dim: string; a: string; b: string });
export interface EvalsDrilldownQuery extends EvalsWindowQuery {
  metric: string;
  dim: string;
}
export interface EvalsExemplarsQuery extends EvalsWindowQuery {
  metric: string;
}

// The exact query each read sends, also used for "Copy MCP read".
export function overviewQuery(query: EvalsWindowQuery) {
  return {
    window: query.window,
    filters: query.filters ?? {},
    include: "sparkline",
    detail: "full",
  };
}
export function metricQuery(query: EvalsMetricQuery) {
  return {
    metric: query.metric,
    window: query.window,
    granularity: query.granularity,
    by: query.by ?? undefined,
    include: "series,distribution,control",
    filters: query.filters ?? {},
    detail: "full",
  };
}
export function compareQuery(query: EvalsCompareQuery) {
  const sides =
    query.mode === "windows"
      ? { a_window: query.a_window, b_window: query.b_window }
      : { window: query.window, dim: query.dim, a: query.a, b: query.b };
  return { metric: query.metric, ...sides, filters: query.filters ?? {} };
}
export function drilldownQuery(query: EvalsDrilldownQuery) {
  return {
    metric: query.metric,
    dim: query.dim,
    window: query.window,
    filters: query.filters ?? {},
    limit: 20,
  };
}
export function exemplarsQuery(query: EvalsExemplarsQuery) {
  const window = /^(\d+)d$/.exec(query.window);
  // The Controller reads exemplars of at most 90 days.
  const bounded = window && Number(window[1]) > 90 ? "90d" : query.window;
  return {
    metric: query.metric,
    window: bounded,
    side: "numerator",
    filters: query.filters ?? {},
    limit: 20,
  };
}

/** The read as an agent would issue it through Matrix MCP. */
export function mcpReadSnippet(
  name: EvalsReadName,
  query: Readonly<Record<string, unknown>>,
): string {
  const flat: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(query)) {
    if (value === undefined || value === null || value === "") continue;
    if (key === "filters" && record(value)) {
      for (const dim of EVALS_FILTER_DIMS) {
        const values = value[dim];
        if (Array.isArray(values) && values.length > 0) flat[dim] = values.join(",");
      }
      continue;
    }
    flat[key] = key === "detail" ? "compact" : value;
  }
  return `matrix.control.read('evals.${name}', ${JSON.stringify({ query: flat })})`;
}
