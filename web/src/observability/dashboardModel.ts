import { stallContextLabels } from "../stallContext";
import {
  OBSERVABILITY_ENGINES,
  OBSERVABILITY_SURFACES,
  OBSERVABILITY_WINDOWS,
  UI_ANOMALY_DOMAINS,
  UI_ANOMALY_LEVELS,
  type BudgetStatus,
  type ObservabilityOverview,
  type SloRow,
  type UiAnomalyDomain,
  type UiAnomalyLevel,
  type UiCoverage,
} from "../api/observabilityApi";

export const OBSERVABILITY_TABS = [
  { value: "performance", label: "Performance", shortcut: "p" },
  { value: "anomalies", label: "Bugs & Anomalies", shortcut: "b" },
  { value: "logs", label: "Logs", shortcut: "o" },
  { value: "storage", label: "Storage & Health", shortcut: "s" },
] as const;
export type ObservabilityTab = (typeof OBSERVABILITY_TABS)[number]["value"];
export type AnomalyDomainFilter = "all" | UiAnomalyDomain | "incidents";
export type AnomalyLevelFilter = "all" | UiAnomalyLevel;

export const WINDOW_OPTIONS = OBSERVABILITY_WINDOWS.map((value) => ({ value, label: value }));
export const SURFACE_OPTIONS = OBSERVABILITY_SURFACES.map((value) => ({
  value,
  label: { all: "All", desktop: "Desktop", mobile: "Mobile" }[value],
}));
export const ENGINE_OPTIONS = OBSERVABILITY_ENGINES.map((value) => ({
  value,
  label: { all: "All", blink: "Blink", webkit: "WebKit", gecko: "Gecko", other: "Other" }[value],
}));
export const LEVEL_OPTIONS = (["all", ...UI_ANOMALY_LEVELS] as const).map((value) => ({
  value,
  label: value === "all" ? "All" : value,
}));

// A response can contain valid individual cohorts even when the overall
// read is partial. Never present an all-clear or green pass in that case.
export function overviewIncomplete(report: ObservabilityOverview): boolean {
  return (
    report.truncated ||
    report.ui_anomalies.truncated ||
    !report.local_query_complete ||
    report.coverage_status === "incomplete" ||
    report.issues.length > 0 ||
    report.slo_rows.some(
      (row) => row.coverage_status !== "valid" || row.budget_status === "incomplete",
    ) ||
    report.omitted_slo_rows > 0 ||
    report.storage.frontend_performance.retention_limited === true
  );
}

export function completePerformance(report: ObservabilityOverview): boolean {
  return report.pilot.enabled && report.coverage_status === "valid" && !overviewIncomplete(report);
}

function delivered(row: SloRow): boolean {
  return (
    row.coverage_status === "valid" && row.delivery_ratio !== null && row.delivery_ratio >= 0.8
  );
}

export function reliablePercentiles(row: SloRow): boolean {
  return delivered(row) && row.sample_count >= 20;
}

export function displayedBudgetStatus(row: SloRow, report: ObservabilityOverview): BudgetStatus {
  // Unbudgeted populations are observations, never SLO verdicts.
  if (row.budget_status === "observed") return "observed";
  if (row.budget_status === "incomplete" || !delivered(row)) return "incomplete";
  if (row.budget_status === "insufficient_samples" || row.sample_count < 20)
    return "insufficient_samples";
  if (
    row.budget_status === "pass" &&
    (!completePerformance(report) ||
      row.p95_upper_ms === null ||
      row.budget_target_ms === undefined ||
      row.p95_overflow)
  )
    return "incomplete";
  return row.budget_status;
}

export function sloKey(row: SloRow): string {
  return JSON.stringify([
    row.operation,
    row.milestone,
    row.platform,
    row.surface,
    row.engine,
    row.build,
    row.source,
    row.outcome,
    row.kind, row.trigger,
    ...Object.keys(stallContextLabels).map((key) => row[key as keyof typeof stallContextLabels]),
  ]);
}

export function formatRatio(value: number | null): string {
  return value === null ? "Not reported" : `${Number((value * 100).toFixed(1))}%`;
}

export function formatCount(value: number | null | undefined): string {
  return value == null ? "Not reported" : value.toLocaleString();
}

export function formatTime(value: number | null | undefined): string {
  return value == null ? "Not reported" : new Date(value).toLocaleString();
}

export function formatUpper(value: number | null | undefined, overflow = false): string {
  return overflow ? "Above range" : value == null ? "—" : `${value.toLocaleString()} ms`;
}

/** Percentiles are non-composable. Show one cohort's bound (or explicitly
 * the largest reported cohort bound), never a mean or merged p95. */
export function mainThreadStallReading(report: ObservabilityOverview) {
  if (!report.local_query_complete || report.truncated || report.ui_anomalies.truncated)
    return { value: "—", detail: "Incomplete read" };
  const active = report.slo_rows.filter(
    (row) =>
      row.operation === "main_thread_stall" &&
      row.milestone === "active" &&
      row.outcome === "completed" &&
      reliablePercentiles(row) &&
      (row.p95_upper_ms !== null || row.p95_overflow),
  );
  if (!active.length) return { value: "—", detail: "No reliable active cohort" };
  const overflow = active.some((row) => row.p95_overflow);
  const upper = Math.max(...active.map((row) => row.p95_upper_ms ?? 0));
  const first = active[0]!;
  return {
    value: formatUpper(upper, overflow),
    detail:
      active.length === 1
        ? `Active · ${first.surface} · ${first.engine} · ${first.build}`
        : `Active · highest bound · ${active.length} shown cohorts`,
  };
}

export function performanceSummary(report: ObservabilityOverview) {
  const rows = report.slo_rows.map((row) => ({ row, status: displayedBudgetStatus(row, report) }));
  return {
    rows,
    passing: completePerformance(report)
      ? rows.filter(({ status }) => status === "pass").length
      : null,
    warnings: rows.filter(({ status }) => status === "warn").length,
    breaches: rows.filter(({ status }) => status === "breach").length,
    stall: mainThreadStallReading(report),
  };
}

export function partialUiCoverage(coverage: UiCoverage): boolean {
  return (
    coverage.truncated ||
    coverage.retention_limited ||
    coverage.issues.length > 0
  );
}

export function anomalyDomainOptions(report: ObservabilityOverview) {
  const counts = new Map<UiAnomalyDomain, number>();
  for (const { domain, count } of report.anomaly_rollups)
    counts.set(domain, (counts.get(domain) ?? 0) + count);
  const partial =
    report.truncated ||
    partialUiCoverage(report.ui_anomalies) ||
    report.omitted_anomaly_rollups > 0;
  const countLabel = (count: number) =>
    partial ? (count === 0 ? "—" : `≥${formatCount(count)}`) : formatCount(count);
  return {
    partial,
    options: [
      {
        value: "all" as const,
        label: `All · ${countLabel([...counts.values()].reduce((a, b) => a + b, 0))}`,
      },
      ...UI_ANOMALY_DOMAINS.map((value) => ({
        value,
        label: `${value} · ${countLabel(counts.get(value) ?? 0)}`,
      })),
      {
        value: "incidents" as const,
        label: `Runtime incidents · ${report.runtime_incidents.length} shown`,
      },
    ],
  };
}
