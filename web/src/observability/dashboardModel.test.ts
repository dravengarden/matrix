import { test } from "bun:test";
import assert from "node:assert/strict";
import type { ObservabilityOverview } from "../api/observabilityApi";
import {
  anomalyDomainOptions,
  displayedBudgetStatus,
  mainThreadStallReading,
  performanceSummary,
  reliablePercentiles,
  formatRatio,
} from "./dashboardModel";
import {
  breachRow,
  incompleteRow,
  overviewFixture,
  sloFixture,
} from "./fixtures/observabilityFixture";
import { sparklineSeries } from "./InlineSparkline";

test("distinct cohorts retain the six closed budget states and reported measurements", () => {
  const report = overviewFixture();
  const summary = performanceSummary(report);
  assert.deepEqual(
    summary.rows.map(({ status }) => status),
    ["breach", "warn", "pass", "insufficient_samples", "observed"],
  );
  assert.equal(summary.passing, 1);
  assert.equal(summary.warnings, 1);
  assert.equal(summary.breaches, 1);
  assert.equal(displayedBudgetStatus(incompleteRow, report), "incomplete");
  assert.equal(reliablePercentiles(incompleteRow), false);
  assert.equal(formatRatio(0), "0%");
  assert.equal(formatRatio(null), "Not reported");
});

test("a truncated, incomplete, retention-limited or disabled overview never yields a green pass", () => {
  const report = overviewFixture();
  for (const partial of [
    { ...report, truncated: true },
    { ...report, local_query_complete: false },
    { ...report, coverage_status: "incomplete" },
    { ...report, coverage_status: "no_data" },
    { ...report, pilot: { enabled: false, scope: "off" } },
    { ...report, omitted_slo_rows: 1 },
    { ...report, ui_anomalies: { ...report.ui_anomalies, truncated: true } },
    {
      ...report,
      storage: {
        ...report.storage,
        frontend_performance: { ...report.storage.frontend_performance, retention_limited: true },
      },
    },
  ] satisfies ObservabilityOverview[]) {
    const summary = performanceSummary(partial);
    assert.equal(summary.passing, null);
    assert.equal(
      summary.rows.some(({ status }) => status === "pass"),
      false,
    );
  }
  assert.equal(displayedBudgetStatus(sloFixture({ delivery_ratio: 0.79 }), report), "incomplete");
  assert.equal(displayedBudgetStatus(sloFixture({ delivery_ratio: null }), report), "incomplete");
  assert.equal(
    displayedBudgetStatus(sloFixture({ sample_count: 19 }), report),
    "insufficient_samples",
  );
});

test("a missing p95 bound cannot be a passing SLO", () => {
  assert.equal(
    displayedBudgetStatus(sloFixture({ p95_upper_ms: null }), overviewFixture()),
    "incomplete",
  );
});

test("stall KPI is the highest reported active cohort bound, never a merged percentile or missing=zero", () => {
  const report = overviewFixture();
  assert.equal(mainThreadStallReading(report).value, "750 ms");
  const differentBuild = {
    ...breachRow,
    engine: "webkit",
    build: "cowboy-v1797700000",
    p95_upper_ms: 250,
  };
  const multi = { ...report, slo_rows: [breachRow, differentBuild] };
  assert.deepEqual(mainThreadStallReading(multi), {
    value: "750 ms",
    detail: "Active · highest bound · 2 shown cohorts",
  });
  assert.equal(
    mainThreadStallReading({
      ...multi,
      slo_rows: [breachRow, { ...differentBuild, p95_upper_ms: null, p95_overflow: true }],
    }).value,
    "Above range",
  );
  assert.equal(mainThreadStallReading({ ...multi, truncated: true }).value, "—");
  assert.equal(
    mainThreadStallReading({ ...multi, slo_rows: [{ ...breachRow, sample_count: 1 }] }).value,
    "—",
  );
  assert.equal(mainThreadStallReading({ ...multi, slo_rows: [] }).value, "—");
});

test("anomaly domain chips are the registered domains, plus bounded runtime incidents, never a false zero for partial rollups", () => {
  const report = overviewFixture();
  report.anomaly_rollups = [report.anomaly_rollups[0]!];
  report.omitted_anomaly_rollups = 3;
  const { options, partial } = anomalyDomainOptions(report);
  assert.equal(partial, true);
  assert.deepEqual(
    options.map(({ value }) => value),
    ["all", "transcript", "richtext", "draft", "queue", "delivery", "network", "signals", "incidents"],
  );
  assert.equal(options[1]?.label, "transcript · ≥4");
  assert.equal(options[2]?.label, "richtext · —");
  assert.equal(options.at(-1)?.label, "Runtime incidents · 1 shown");
  report.omitted_anomaly_rollups = 0;
  report.ui_anomalies = {
    ...report.ui_anomalies,
    retention_limited: false,
  };
  assert.equal(anomalyDomainOptions(report).options[2]?.label, "richtext · 0");
});

test("sparkline gaps keep isolated points and report missing buckets, not fabricated zeroes", () => {
  const series = sparklineSeries([
    [0, 20, 0],
    [1, 0, null],
    [2, 20, 100],
    [3, 20, 200],
  ]);
  assert.equal(series.points.length, 3);
  assert.match(series.path, /^M[^M]+ M[^M]+ L/);
  assert.equal(series.label, "p95 upper bounds, 3 of 4 buckets reported; min 0 ms, max 200 ms");
  assert.equal(sparklineSeries([[0, 1, null]]).path, "");
  assert.equal(sparklineSeries([[0, 1, 500]]).path, "");
  assert.equal(sparklineSeries([]).label, "No reported p95 trend");
});
