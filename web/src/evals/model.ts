// Pure formatting, failure classification and CSV projections for the Evals
// workspace. Labels are observational: no verdict words, colours or icons.
import {
  EvalsReadError,
  type EvalsCompare,
  type EvalsControl,
  type EvalsDelta,
  type EvalsDistribution,
  type EvalsDrilldownRow,
  type EvalsExemplarSession,
  type EvalsHealth,
  type EvalsInterval,
  type EvalsOverview,
  type EvalsSeries,
  type EvalsUnit,
} from "./api/evalsApi";
import type { CsvTable } from "./csv";
import type { EvalsGranularity, EvalsWindow } from "./deepLink";

const COUNT = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });
const COMPACT = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });

function trim(value: number, digits: number): string {
  return Number(value.toFixed(digits)).toString();
}

export function formatValue(value: number | null | undefined, unit: EvalsUnit): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  switch (unit) {
    case "ratio":
      return `${trim(value * 100, Math.abs(value) < 0.01 ? 2 : 1)}%`;
    case "percent":
      return `${trim(value, 1)}%`;
    case "ms":
      return Math.abs(value) >= 1000 ? `${trim(value / 1000, 2)} s` : `${trim(value, 0)} ms`;
    case "bytes":
      return formatBytes(value);
    case "usd":
      return `$${value.toFixed(Math.abs(value) < 1 ? 4 : 2)}`;
    case "tokens":
    case "count":
      return Math.abs(value) >= 10_000
        ? COMPACT.format(value)
        : trim(value, Math.abs(value) < 10 ? 2 : 1);
  }
}

export function formatBytes(value: number): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let scaled = value;
  let index = 0;
  while (Math.abs(scaled) >= 1024 && index < units.length - 1) {
    scaled /= 1024;
    index += 1;
  }
  return `${trim(scaled, index === 0 ? 0 : 1)} ${units[index]}`;
}

export function formatCount(value: number | null | undefined): string {
  return value === null || value === undefined ? "—" : COUNT.format(value);
}

export function formatInterval(ci: EvalsInterval, unit: EvalsUnit): string | null {
  return ci ? `[${formatValue(ci[0], unit)}, ${formatValue(ci[1], unit)}]` : null;
}

const REASONS: Record<string, string> = {
  no_exposure: "nothing to count",
  insufficient_units: "too few sessions",
  budget_exhausted: "read budget exhausted",
  short_baseline: "fewer than 14 baseline days",
  degenerate_baseline: "baseline has no variation",
};

export function reasonLabel(reason: string | null | undefined): string {
  if (!reason) return "not reported";
  return REASONS[reason] ?? reason.replaceAll("_", " ");
}

/** "[a, b]" or "No CI: <reason>". */
export function intervalLabel(
  ci: EvalsInterval,
  reason: string | null | undefined,
  unit: EvalsUnit,
): string {
  return formatInterval(ci, unit) ?? `No CI: ${reasonLabel(reason)}`;
}

function signed(text: string, value: number): string {
  return value > 0 ? `+${text}` : value < 0 ? text.replace(/^-/, "−") : text;
}

/** Differences of ratios are percentage points, not relative percentages. */
export function formatDifference(value: number | null, unit: EvalsUnit): string {
  if (value === null || !Number.isFinite(value)) return "—";
  if (unit === "ratio")
    return signed(`${trim(value * 100, Math.abs(value) < 0.01 ? 2 : 1)} pp`, value);
  return signed(formatValue(value, unit), value);
}

export function formatRelative(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return "—";
  return signed(`${trim(value * 100, 1)}%`, value);
}

export function differenceInterval(ci: EvalsInterval, unit: EvalsUnit): string | null {
  return ci ? `[${formatDifference(ci[0], unit)}, ${formatDifference(ci[1], unit)}]` : null;
}

export function relativeInterval(ci: EvalsInterval): string | null {
  return ci ? `[${formatRelative(ci[0])}, ${formatRelative(ci[1])}]` : null;
}

export interface DeltaText {
  absolute: string;
  absoluteCi: string | null;
  relative: string | null;
  relativeCi: string | null;
  note: string | null;
}

export function deltaText(
  delta: EvalsDelta | null,
  unavailable: string | null | undefined,
  unit: EvalsUnit,
): DeltaText {
  if (!delta)
    return {
      absolute: "—",
      absoluteCi: null,
      relative: null,
      relativeCi: null,
      note: `No comparison: ${reasonLabel(unavailable)}`,
    };
  return {
    absolute: formatDifference(delta.estimate, unit),
    absoluteCi: differenceInterval(delta.ci, unit),
    relative: delta.relative ? formatRelative(delta.relative.estimate) : null,
    relativeCi: delta.relative ? relativeInterval(delta.relative.ci) : null,
    note: delta.ci ? null : `No CI: ${reasonLabel(delta.ci_unavailable ?? unavailable)}`,
  };
}

export function formatTimestamp(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  return new Date(ms).toISOString().replace("T", " ").slice(0, 16) + " UTC";
}

export function formatDay(ms: number): string {
  return new Date(ms).toISOString().slice(0, 10);
}

export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 90) return `${seconds}s`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 90) return `${minutes}m`;
  const hours = Math.round(minutes / 60);
  return hours < 48 ? `${hours}h` : `${Math.round(hours / 24)}d`;
}

export function freshnessLabel(
  completeThroughMs: number | undefined,
  asOfMs: number | undefined,
): string {
  if (completeThroughMs === undefined || asOfMs === undefined) return "Freshness not reported";
  return `Complete through ${formatTimestamp(completeThroughMs)} (${formatDuration(asOfMs - completeThroughMs)} behind)`;
}

export function directionLabel(direction: string): string {
  return direction === "higher_is_better"
    ? "higher is better"
    : direction === "lower_is_better"
      ? "lower is better"
      : "no preferred direction";
}

/** What the controller does with a failed read. */
export type ReadFailure =
  | { kind: "off" }
  | { kind: "forbidden"; message: string }
  | { kind: "retry"; delayMs: number; attempt: number }
  | { kind: "error"; message: string };

export const EVALS_MAX_RETRIES = 3;

export function classifyReadFailure(error: unknown, attempt: number): ReadFailure {
  if (error instanceof EvalsReadError) {
    if (error.status === 409 && error.code === "evals_off") return { kind: "off" };
    if (error.status === 403) return { kind: "forbidden", message: error.message };
    if (error.status === 429 && attempt < EVALS_MAX_RETRIES) {
      const delayMs = Math.min(10_000, Math.max(500, error.retryAfterMs ?? 2_000));
      return { kind: "retry", delayMs, attempt: attempt + 1 };
    }
    if (error.status === 429)
      return { kind: "error", message: "Evals reads are busy. Try Refresh in a moment." };
    return { kind: "error", message: error.message };
  }
  return {
    kind: "error",
    message: error instanceof Error ? error.message : "Could not read Evals. Try Refresh.",
  };
}

export function omittedLabel(omitted: Record<string, number> | undefined): string | null {
  const parts = Object.entries(omitted ?? {})
    .filter(([, count]) => count > 0)
    .map(([field, count]) => `${count} ${field.replaceAll("_", " ")}`);
  return parts.length > 0 ? `Omitted from this response: ${parts.join(", ")}.` : null;
}

// CSV projections: raw numbers, so spreadsheets can recompute.
const ci = (interval: EvalsInterval) => [interval?.[0] ?? null, interval?.[1] ?? null] as const;

export function scorecardCsv(overview: EvalsOverview): CsvTable {
  return {
    name: "scorecard",
    header: [
      "domain",
      "metric",
      "version",
      "role",
      "unit",
      "direction",
      "lifecycle",
      "estimate",
      "ci_lower",
      "ci_upper",
      "ci_method",
      "ci_unavailable",
      "n_units",
      "n_events",
      "delta_estimate",
      "delta_ci_lower",
      "delta_ci_upper",
      "delta_relative",
      "projector_lag_ms",
      "capture_drop_rate",
      "excluded_facts",
    ],
    rows: overview.domains.flatMap((domain) =>
      domain.metrics.map((m) => [
        domain.domain,
        m.metric,
        m.version,
        m.role,
        m.unit,
        m.direction,
        m.lifecycle,
        m.estimate,
        ...ci(m.ci),
        m.ci_method,
        m.ci_unavailable,
        m.n_units,
        m.n_events,
        m.delta?.estimate ?? null,
        ...ci(m.delta?.ci ?? null),
        m.delta?.relative?.estimate ?? null,
        m.coverage.projector_lag_ms,
        m.coverage.capture_drop_rate,
        m.coverage.excluded_facts,
      ]),
    ),
  };
}

export function seriesCsv(name: string, series: readonly EvalsSeries[]): CsvTable {
  return {
    name,
    header: [
      "stratum",
      "bucket_start_utc",
      "estimate",
      "ci_lower",
      "ci_upper",
      "n_units",
      "partial",
    ],
    rows: series.flatMap((s) =>
      s.points.map((p) => [
        s.stratum ?? "all",
        new Date(p.bucket_start_ms).toISOString(),
        p.estimate,
        ...ci(p.ci),
        p.n_units,
        p.partial,
      ]),
    ),
  };
}

export function distributionCsv(distribution: EvalsDistribution): CsvTable {
  const ecdf = new Map(distribution.ecdf.map((point) => [point.upper, point.p]));
  return {
    name: "distribution",
    header: ["lower", "upper", "count", "ecdf"],
    rows: distribution.buckets.map((b) => [b.lower, b.upper, b.count, ecdf.get(b.upper) ?? null]),
  };
}

export function controlCsv(
  control: EvalsControl,
  values: ReadonlyMap<number, number | null>,
): CsvTable {
  return {
    name: "control-chart",
    header: ["bucket_start_utc", "value", "center", "lcl", "ucl", "signal"],
    rows: control.points.map((p) => [
      new Date(p.bucket_start_ms).toISOString(),
      p.value ?? values.get(p.bucket_start_ms) ?? null,
      control.center,
      p.lcl,
      p.ucl,
      p.signal,
    ]),
  };
}

export function drilldownCsv(dim: string, rows: readonly EvalsDrilldownRow[]): CsvTable {
  return {
    name: `drilldown-${dim}`,
    header: [
      "value",
      "estimate",
      "ci_lower",
      "ci_upper",
      "shrunk",
      "shrunk_unavailable",
      "n_units",
      "n_events",
      "excess_share",
    ],
    rows: rows.map((r) => [
      r.value,
      r.estimate,
      ...ci(r.ci),
      r.shrunk,
      r.shrunk_unavailable,
      r.n_units,
      r.n_events,
      r.excess_share,
    ]),
  };
}

export function compareCsv(result: EvalsCompare): CsvTable {
  return {
    name: "compare",
    header: ["side", "estimate", "ci_lower", "ci_upper", "n_units", "n_events"],
    rows: [
      ["a", result.a.estimate, ...ci(result.a.ci), result.a.n_units, result.a.n_events],
      ["b", result.b.estimate, ...ci(result.b.ci), result.b.n_units, result.b.n_events],
      [
        "difference",
        result.difference.estimate,
        ...ci(result.difference.ci),
        result.shared_units,
        null,
      ],
      [
        "relative",
        result.relative?.estimate ?? null,
        ...ci(result.relative?.ci ?? null),
        null,
        null,
      ],
    ],
  };
}

export function exemplarsCsv(sessions: readonly EvalsExemplarSession[]): CsvTable {
  return {
    name: "exemplars",
    header: ["session_id", "session_created_utc", "events", "first_utc", "last_utc"],
    rows: sessions.map((s) => [
      s.session_id,
      new Date(s.session_created_at_ms).toISOString(),
      s.events,
      new Date(s.first_at_ms).toISOString(),
      new Date(s.last_at_ms).toISOString(),
    ]),
  };
}

export function healthTables(
  health: EvalsHealth,
): Record<"lanes" | "projectors" | "facts", CsvTable> {
  return {
    lanes: {
      name: "lanes-24h",
      header: ["lane", "family", "emitted", "dropped", "lag_ms_p95"],
      rows: (health.lanes_24h ?? []).map((l) => [
        l.lane,
        l.family,
        l.emitted,
        l.dropped,
        l.lag_ms_p95,
      ]),
    },
    projectors: {
      name: "projectors",
      header: ["family", "cursor_age_ms", "rows_projected", "last_error_code"],
      rows: health.projectors.map((p) => [
        p.family,
        p.cursor_age_ms,
        p.rows_projected,
        p.last_error_code,
      ]),
    },
    facts: {
      name: "facts-24h",
      header: ["family", "rows", "schema_version"],
      rows: health.facts_24h.map((f) => [
        f.family,
        f.rows,
        health.schemas?.find((s) => s.family === f.family)?.schema_version ?? null,
      ]),
    },
  };
}

/** Hourly series of more than 7 days are too long for the charts. */
export function effectiveGranularity(
  window: EvalsWindow,
  granularity: EvalsGranularity,
): EvalsGranularity {
  return granularity === "hour" && (window === "28d" || window === "90d") ? "day" : granularity;
}
