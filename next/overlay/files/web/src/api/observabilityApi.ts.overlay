import { uiResponseLabels, type UiResponseLabels } from "../uiResponseLabels";
import { stallContextLabels, type StallContext } from "../stallContext";
import { apiFetch, apiFetchJson } from "./httpClient";

export const OBSERVABILITY_WINDOWS = ["1h", "24h", "7d"] as const;
export const OBSERVABILITY_SURFACES = ["all", "desktop", "mobile"] as const;
export const OBSERVABILITY_ENGINES = ["all", "blink", "webkit", "gecko", "other"] as const;
export { UI_TELEMETRY_DOMAINS as UI_ANOMALY_DOMAINS } from "../signalCodes.generated";
import { UI_TELEMETRY_DOMAINS as UI_ANOMALY_DOMAINS } from "../signalCodes.generated";
export const UI_ANOMALY_LEVELS = ["warning", "error", "critical"] as const;
export const COVERAGE_STATUSES = ["valid", "incomplete", "no_data"] as const;
export const BUDGET_STATUSES = [
  "pass",
  "warn",
  "breach",
  "insufficient_samples",
  "incomplete",
  "observed",
] as const;

export type ObservabilityWindow = (typeof OBSERVABILITY_WINDOWS)[number];
export type SurfaceFilter = (typeof OBSERVABILITY_SURFACES)[number];
export type EngineFilter = (typeof OBSERVABILITY_ENGINES)[number];
export type UiAnomalyDomain = (typeof UI_ANOMALY_DOMAINS)[number];
export type UiAnomalyLevel = (typeof UI_ANOMALY_LEVELS)[number];
export type CoverageStatus = (typeof COVERAGE_STATUSES)[number];
export type BudgetStatus = (typeof BUDGET_STATUSES)[number];

// Additive analytical metadata. Older Controllers return the same v1 core
// fields without the resolution, omissions and continuation metadata.
export interface ResolvedTimeRange {
  from_ms: number;
  to_ms: number;
  duration_ms: number;
  bucket_ms: number;
  source: "default" | "window" | "range";
  window: string;
  canonical: string;
}

export interface ResolvedAnalyticalQuery {
  window: ResolvedTimeRange;
  filters: Record<string, string[] | string | null>;
  include_trends?: boolean;
  limit?: number;
}

export interface OverviewQuery {
  window: ObservabilityWindow;
  surface: SurfaceFilter;
  engine: EngineFilter;
  refresh?: boolean;
}

export const UI_ANOMALY_LIMIT = 50;
export interface UiAnomaliesQuery {
  window: ObservabilityWindow;
  domain?: UiAnomalyDomain;
  code?: string;
  level?: UiAnomalyLevel;
  trace_id?: string;
  limit?: number;
}

// The v1 projections are bounded aggregates; no raw OTLP points, page IDs,
// diagnostic details or owner identities belong in this interface.
export type TrendPoint = readonly [
  start_ms: number,
  sample_count: number,
  p95_upper_ms: number | null,
];

export interface DeliveryCounts {
  observed_begun: number;
  delivered_ends: number;
  dropped_active: number;
  dropped_buffer: number;
  missing_samples: number;
  pending_after: number;
  sequence_gaps: number;
}

export interface SloRow extends Partial<StallContext>, Partial<UiResponseLabels> {
  operation: string;
  milestone: string;
  platform: string;
  surface: string;
  engine: string;
  build: string;
  source: string;
  outcome: string;
  sample_count: number;
  delivery_ratio: number | null;
  delivery?: DeliveryCounts;
  coverage_status: CoverageStatus;
  budget_status: BudgetStatus;
  budget_id?: string;
  budget_target_ms?: number;
  budget_breach_ms?: number;
  over_budget_samples?: number;
  p50_upper_ms: number | null;
  p95_upper_ms: number | null;
  p99_upper_ms: number | null;
  p95_overflow?: boolean;
  trend?: TrendPoint[];
}

export interface UiAnomaly {
  ts_ms: number;
  level: UiAnomalyLevel;
  domain: UiAnomalyDomain;
  code: string;
  surface: string;
  build: string;
  trace_id?: string;
  summary: string;
}

export interface UiAnomalyRollup {
  domain: UiAnomalyDomain;
  code: string;
  level: UiAnomalyLevel;
  count: number;
  latest_ms: number;
}

export interface UiCoverage {
  oldest_record_ms: number | null;
  retention_limited: boolean;
  truncated: boolean;
  issues: string[];
}

export interface UiAnomalyReport extends UiCoverage {
  schema: "cowboy.observability.ui-anomalies/v1";
  window: ObservabilityWindow;
  from_ms: number;
  to_ms: number;
  items: UiAnomaly[];
  omitted_items: number;
  resolved_query?: ResolvedAnalyticalQuery;
  next_cursor?: string | null;
  next_hint?: string;
}

export interface RuntimeIncident {
  occurred_at_ms: number;
  classification: string;
  severity: string;
  state: string;
  summary: string;
  session_id: string | null;
  trace_id: string | null;
}

export interface StorePolicy {
  retain_seconds: number;
  rotate_seconds: number;
  segment_bytes: number;
  max_bytes: number;
  // The local stores and Vela share capacity fields, not their format.
  schema?: number;
  forward_runtime?: boolean;
  zstd_level?: number;
}

export interface StoreCounters {
  accepted: number;
  accepted_events?: number;
  refused: number;
  dropped: number;
  errors: number;
  // Vela maintains its own store, so UI logs do not report these.
  maintenance_runs?: number;
  maintenance_failures?: number;
}

export interface StoreHealth {
  available: boolean;
  // Unavailable and unmeasured stores supply only the health counters.
  bytes_used?: number;
  segment_count?: number;
  policy?: StorePolicy;
  oldest_record_ms?: number | null;
  retention_limited?: boolean;
  evictions?: number;
  expired_records?: number;
  maintained_ms?: number;
  health: StoreCounters;
}

export interface RuntimeStorageHealth {
  db_bytes: number | null;
  daemon_rss_bytes: number | null;
  daemon_rss_peak_bytes: number | null;
  cgroup_memory_bytes: number | null;
  cgroup_memory_peak_bytes: number | null;
}

export interface PilotStatus {
  enabled: boolean;
  scope: string;
}

export interface ObservabilityOverview {
  schema: "cowboy.observability.overview/v1";
  window: ObservabilityWindow;
  from_ms: number;
  to_ms: number;
  pilot: PilotStatus;
  storage: {
    frontend_performance: StoreHealth;
    ui_logs: StoreHealth;
    controller_logs: StoreHealth;
    runtime: RuntimeStorageHealth;
  };
  coverage_status: CoverageStatus;
  local_query_complete: boolean;
  unobserved_page_tail: "unknown";
  slo_rows: SloRow[];
  omitted_slo_rows: number;
  resolved_query?: ResolvedAnalyticalQuery;
  matched_slo_rows?: number;
  status_counts?: Record<BudgetStatus, number>;
  response_budget_exhausted?: boolean;
  runtime_incidents_truncated?: boolean;
  next_hint?: string;
  anomaly_rollups: UiAnomalyRollup[];
  omitted_anomaly_rollups: number;
  ui_anomalies: UiCoverage;
  runtime_incidents: RuntimeIncident[];
  omitted_runtime_incidents?: number;
  truncated: boolean;
  issues: string[];
}

export class ObservabilityReadError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
    this.name = "ObservabilityReadError";
  }
}

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function number(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

function nullableNumber(value: unknown): boolean {
  return value === null || number(value);
}

function optionalNumber(value: unknown): boolean {
  return value === undefined || number(value);
}

function strings(value: Record<string, unknown>, keys: readonly string[]): boolean {
  return keys.every((key) => typeof value[key] === "string");
}

function numbers(value: Record<string, unknown>, keys: readonly string[]): boolean {
  return keys.every((key) => number(value[key]));
}

function booleans(value: Record<string, unknown>, keys: readonly string[]): boolean {
  return keys.every((key) => typeof value[key] === "boolean");
}

function oneOf(value: unknown, choices: readonly string[]): boolean {
  return typeof value === "string" && choices.includes(value);
}

function array(value: unknown, valid: (item: unknown) => boolean, limit: number): boolean {
  return Array.isArray(value) && value.length <= limit && value.every(valid);
}

function issueList(value: unknown): boolean {
  return Array.isArray(value) && value.every((item) => typeof item === "string");
}

function trendPoint(value: unknown): boolean {
  return (
    Array.isArray(value) &&
    value.length === 3 &&
    number(value[0]) &&
    number(value[1]) &&
    nullableNumber(value[2])
  );
}

function sloRow(value: unknown): boolean {
  return (
    record(value) &&
    strings(value, [
      "operation",
      "milestone",
      "platform",
      "surface",
      "engine",
      "build",
      "source",
      "outcome",
    ]) &&
    ((value.milestone !== "context" && value.milestone !== "observed") ||
      Object.entries(stallContextLabels).every(([key, allowed]) => oneOf(value[key], allowed))) &&
    (value.operation !== "ui.response" ||
      Object.entries(uiResponseLabels).every(([key, allowed]) => oneOf(value[key], allowed))) &&
    number(value.sample_count) &&
    nullableNumber(value.delivery_ratio) &&
    oneOf(value.coverage_status, COVERAGE_STATUSES) &&
    oneOf(value.budget_status, BUDGET_STATUSES) &&
    optionalNumber(value.budget_target_ms) &&
    nullableNumber(value.p50_upper_ms) &&
    nullableNumber(value.p95_upper_ms) &&
    nullableNumber(value.p99_upper_ms) &&
    (value.p95_overflow === undefined || typeof value.p95_overflow === "boolean") &&
    (value.trend === undefined || array(value.trend, trendPoint, 12))
  );
}

function anomalyLabels(value: Record<string, unknown>): boolean {
  return (
    oneOf(value.domain, UI_ANOMALY_DOMAINS) &&
    oneOf(value.level, UI_ANOMALY_LEVELS) &&
    typeof value.code === "string"
  );
}

function anomaly(value: unknown): boolean {
  return (
    record(value) &&
    anomalyLabels(value) &&
    number(value.ts_ms) &&
    strings(value, ["surface", "build", "summary"]) &&
    (value.trace_id === undefined || typeof value.trace_id === "string")
  );
}

function rollup(value: unknown): boolean {
  return record(value) && anomalyLabels(value) && numbers(value, ["count", "latest_ms"]);
}

function incident(value: unknown): boolean {
  return (
    record(value) &&
    number(value.occurred_at_ms) &&
    strings(value, ["classification", "severity", "state", "summary"]) &&
    [value.session_id, value.trace_id].every((id) => id === null || typeof id === "string")
  );
}

function uiCoverage(value: unknown): boolean {
  return (
    record(value) &&
    nullableNumber(value.oldest_record_ms) &&
    booleans(value, ["retention_limited", "truncated"]) &&
    issueList(value.issues)
  );
}

function storeHealth(value: unknown): boolean {
  if (!record(value) || typeof value.available !== "boolean" || !record(value.health)) return false;
  if (
    !numbers(value.health, ["accepted", "refused", "dropped", "errors"]) ||
    !optionalNumber(value.health.accepted_events) ||
    !optionalNumber(value.health.maintenance_runs) ||
    !optionalNumber(value.health.maintenance_failures)
  )
    return false;
  if (!value.available) return true;
  // A store may be there without its measurements. A part of them is an error.
  const measured = ["bytes_used", "segment_count", "retention_limited", "oldest_record_ms", "policy"];
  if (measured.every((key) => value[key] === undefined)) return true;
  return (
    numbers(value, ["bytes_used", "segment_count"]) &&
    booleans(value, ["retention_limited"]) &&
    nullableNumber(value.oldest_record_ms) &&
    record(value.policy) &&
    numbers(value.policy, ["retain_seconds", "rotate_seconds", "segment_bytes", "max_bytes"]) &&
    optionalNumber(value.expired_records) &&
    optionalNumber(value.maintained_ms) &&
    optionalNumber(value.evictions)
  );
}

function storage(value: unknown): boolean {
  return (
    record(value) &&
    [value.frontend_performance, value.ui_logs, value.controller_logs].every(storeHealth) &&
    record(value.runtime) &&
    [
      "db_bytes",
      "daemon_rss_bytes",
      "daemon_rss_peak_bytes",
      "cgroup_memory_bytes",
      "cgroup_memory_peak_bytes",
    ].every((key) => nullableNumber((value.runtime as Record<string, unknown>)[key]))
  );
}

function windowMatches(value: Record<string, unknown>, window: ObservabilityWindow): boolean {
  return (
    value.window === window &&
    number(value.from_ms) &&
    number(value.to_ms) &&
    value.to_ms >= value.from_ms
  );
}

function optionalBoolean(value: unknown): boolean {
  return value === undefined || typeof value === "boolean";
}

function optionalResolution(value: Record<string, unknown>): boolean {
  const query = value.resolved_query;
  if (query === undefined) return true;
  if (!record(query) || !record(query.window) || !record(query.filters)) return false;
  const range = query.window;
  return (
    range.window === value.window &&
    range.from_ms === value.from_ms &&
    range.to_ms === value.to_ms &&
    numbers(range, ["duration_ms", "bucket_ms"]) &&
    typeof range.canonical === "string" &&
    oneOf(range.source, ["window", "default", "range"]) &&
    Object.values(query.filters).every(
      (filter) =>
        filter === null ||
        typeof filter === "string" ||
        array(filter, (item) => typeof item === "string", 16),
    ) &&
    optionalBoolean(query.include_trends) &&
    optionalNumber(query.limit)
  );
}

function parseOverview(value: unknown, window: ObservabilityWindow): ObservabilityOverview {
  if (
    !record(value) ||
    value.schema !== "cowboy.observability.overview/v1" ||
    !windowMatches(value, window) ||
    !record(value.pilot) ||
    typeof value.pilot.enabled !== "boolean" ||
    typeof value.pilot.scope !== "string" ||
    !storage(value.storage) ||
    !oneOf(value.coverage_status, COVERAGE_STATUSES) ||
    !booleans(value, ["local_query_complete", "truncated"]) ||
    value.unobserved_page_tail !== "unknown" ||
    !array(value.slo_rows, sloRow, 24) ||
    !array(value.anomaly_rollups, rollup, 20) ||
    !array(value.runtime_incidents, incident, 10) ||
    !uiCoverage(value.ui_anomalies) ||
    !numbers(value, ["omitted_slo_rows", "omitted_anomaly_rollups"]) ||
    !optionalNumber(value.omitted_runtime_incidents) ||
    !optionalNumber(value.matched_slo_rows) ||
    !optionalBoolean(value.response_budget_exhausted) ||
    !optionalBoolean(value.runtime_incidents_truncated) ||
    (value.status_counts !== undefined &&
      (!record(value.status_counts) || !numbers(value.status_counts, BUDGET_STATUSES))) ||
    !optionalResolution(value) ||
    !issueList(value.issues)
  ) {
    throw new Error("Unsupported or incomplete observability overview response.");
  }
  return value as unknown as ObservabilityOverview;
}

function parseAnomalies(value: unknown, window: ObservabilityWindow): UiAnomalyReport {
  if (
    !record(value) ||
    value.schema !== "cowboy.observability.ui-anomalies/v1" ||
    !windowMatches(value, window) ||
    !uiCoverage(value) ||
    !array(value.items, anomaly, UI_ANOMALY_LIMIT) ||
    !number(value.omitted_items) ||
    !optionalResolution(value) ||
    (value.next_cursor !== undefined &&
      value.next_cursor !== null &&
      (typeof value.next_cursor !== "string" || value.next_cursor.length > 256))
  ) {
    throw new Error("Unsupported or incomplete UI anomaly response.");
  }
  return value as unknown as UiAnomalyReport;
}

async function readJson(
  path: string,
  query: URLSearchParams,
  signal?: AbortSignal,
): Promise<unknown> {
  const response = await apiFetch(`${path}?${query}`, {
    method: "GET",
    cache: "no-store",
    headers: { "x-matrix-signal-domains": "extended" },
    ...(signal === undefined ? {} : { signal }),
  });
  if (!response.ok) {
    throw new ObservabilityReadError(
      response.status,
      response.status === 403
        ? "Observability is available to operators only."
        : `Observability evidence unavailable (HTTP ${response.status}).`,
    );
  }
  return apiFetchJson(response);
}

export async function fetchObservabilityOverview(
  query: OverviewQuery,
  signal?: AbortSignal,
): Promise<ObservabilityOverview> {
  const params = new URLSearchParams({
    window: query.window,
    surface: query.surface,
    engine: query.engine,
    include_trends: "true",
  });
  if (query.refresh) params.set("refresh", "true");
  return parseOverview(await readJson("/api/observability/overview", params, signal), query.window);
}

export async function fetchUiAnomalies(
  query: UiAnomaliesQuery,
  signal?: AbortSignal,
): Promise<UiAnomalyReport> {
  const params = new URLSearchParams({
    window: query.window,
    limit: String(query.limit ?? UI_ANOMALY_LIMIT),
  });
  for (const key of ["domain", "code", "level", "trace_id"] as const) {
    const value = query[key];
    if (value !== undefined) params.set(key, value);
  }
  return parseAnomalies(
    await readJson("/api/observability/ui-anomalies", params, signal),
    query.window,
  );
}

export type PerfHandoffTarget =
  | { kind: "slo"; row: SloRow; status: BudgetStatus }
  | { kind: "anomaly"; row: UiAnomaly }
  | { kind: "incident"; row: RuntimeIncident };

function queryCall(name: string, fields: Record<string, string>): string {
  const entries = Object.entries(fields).map(([key, value]) => `${key}: ${JSON.stringify(value)}`);
  return `${name}({ query: {${entries.length ? ` ${entries.join(", ")} ` : ""}} })`;
}

/** A clipboard prompt contains bounded cohort/trace metadata, not log bodies
 * or raw events. All parameters use the actual MCP read query envelope. */
export function buildPerfHandoffPrompt(
  window: ObservabilityWindow,
  target: PerfHandoffTarget,
): string {
  const overview = queryCall("diagnostics.observability_overview", { window });
  switch (target.kind) {
    case "slo": {
      const { row, status } = target;
      const p95 = row.p95_overflow
        ? "above histogram range"
        : row.p95_upper_ms === null
          ? "not reported"
          : `${row.p95_upper_ms}ms`;
      const ratio =
        row.delivery_ratio === null
          ? "not reported"
          : `${Number((row.delivery_ratio * 100).toFixed(1))}%`;
      return `/matrix:perf Investigate ${row.operation} (milestone=${row.milestone}, surface=${row.surface}, engine=${row.engine}, platform=${row.platform}, build=${row.build}, source=${row.source}, outcome=${row.outcome}, window=${window}): status=${status}${status !== row.budget_status ? ` (reported=${row.budget_status})` : ""}, p95_upper=${p95}, samples=${row.sample_count}, coverage=${ratio}. Read ${overview}.`;
    }
    case "anomaly": {
      const { row } = target;
      const query = row.trace_id
        ? { window, trace_id: row.trace_id }
        : { window, domain: row.domain, code: row.code, level: row.level };
      return `/matrix:perf Investigate UI anomaly ${row.code} (domain=${row.domain}, surface=${row.surface}, build=${row.build}, level=${row.level}, ts_ms=${row.ts_ms}, trace_id=${row.trace_id ?? "not reported"}). Read ${queryCall("diagnostics.ui_anomalies", query)}.`;
    }
    case "incident": {
      const { row } = target;
      return `/matrix:perf Investigate runtime incident ${row.classification} (severity=${row.severity}, state=${row.state}, occurred_at_ms=${row.occurred_at_ms}, session_id=${row.session_id ?? "not reported"}, trace_id=${row.trace_id ?? "not reported"}, window=${window}). Read ${overview} and ${queryCall("diagnostics.incidents", {})}.`;
    }
  }
}
