import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { BugsAnomaliesPanel } from "./BugsAnomaliesPanel";
import { StorageHealthPanel } from "./StorageHealthPanel";
import { PerformanceSloPanel } from "./PerformanceSloPanel";
import { anomalyDomainOptions, performanceSummary } from "./dashboardModel";
import { anomaliesFixture, incompleteRow, overviewFixture } from "./fixtures/observabilityFixture";

const handoff = { onCopy: () => {}, copyFeedback: null };
const noMutation = (html: string) => {
  assert.doesNotMatch(
    html,
    /<form\b|contenteditable="true"|type="submit"|type="checkbox"|aria-label="(Reset|Clear|Recover|Delete|Configure)/i,
  );
};

test("performance panel renders all reported cohort dimensions, upper bounds, coverage and copy actions", () => {
  const report = overviewFixture();
  const render = () =>
    renderToStaticMarkup(
      createElement(PerformanceSloPanel, {
        report,
        summary: performanceSummary(report),
        surface: "all",
        engine: "all",
        onSurface: () => {},
        onEngine: () => {},
        compact: true,
        handoff,
      }),
    );
  const html = render();
  for (const value of [
    'data-slo-status="pass"',
    'data-slo-status="warn"',
    'data-slo-status="breach"',
    'data-slo-status="insufficient_samples"',
    'data-slo-status="observed"',
    "cowboy-v1797768000",
    "97%",
    "750 ms",
    "p50",
    "p95",
    "p99",
    "desktop · blink · web",
    "replica · completed",
    "p95 target",
  ])
    assert.ok(html.includes(value), value);
  assert.equal((html.match(/aria-label="Copy \/matrix:perf"/g) ?? []).length, 3);
  assert.match(html, /role="img" aria-label="p95 upper bounds/);
  noMutation(html);
  report.truncated = true;
  report.slo_rows.push(incompleteRow);
  const incomplete = render();
  assert.doesNotMatch(incomplete, /data-slo-status="pass"|data-ui-status-badge="success"/);
  assert.match(incomplete, /data-slo-status="incomplete"/);
  assert.ok(incomplete.includes("No complete verdict"));
  assert.equal((incomplete.match(/aria-label="Copy \/matrix:perf"/g) ?? []).length, 5);
});

test("anomaly and incident lists show scoped rows, trace markers, retention and one clipboard action per row", () => {
  const report = overviewFixture();
  const render = (domain: "all" | "incidents") =>
    renderToStaticMarkup(
      createElement(BugsAnomaliesPanel, {
        report,
        domains: anomalyDomainOptions(report),
        anomalies: { status: "ready", data: anomaliesFixture() },
        domain,
        level: "all",
        compact: false,
        onDomain: () => {},
        onLevel: () => {},
        handoff,
      }),
    );
  const ui = render("all");
  assert.match(ui, /Retention-limited UI evidence/);
  assert.match(ui, /Trace · s:sess-fixture123/);
  assert.match(ui, /Trace ID not reported/);
  assert.equal((ui.match(/aria-label="Copy \/matrix:perf"/g) ?? []).length, 2);
  assert.doesNotMatch(ui, /Worker exited unexpectedly/);
  noMutation(ui);
  const incidents = render("incidents");
  assert.match(incidents, /Worker exited unexpectedly/);
  assert.equal((incidents.match(/aria-label="Copy \/matrix:perf"/g) ?? []).length, 1);
  noMutation(incidents);
});

test("storage panel shows actual cap and counter readings, not editable policy or unknown-as-zero", () => {
  const report = overviewFixture();
  report.storage.controller_logs = {
    available: false,
    health: report.storage.controller_logs.health,
  };
  const html = renderToStaticMarkup(createElement(StorageHealthPanel, { report }));
  for (const value of [
    "Frontend performance",
    "3.0 MB",
    "16.0 MB",
    "Segments",
    "Evicted segments",
    "Maintenance failures",
    "Controller logs",
    "Store unavailable",
    "UI logs",
    "512.0 MB",
    "Oldest retained record is after the requested start.",
    "42.0 MB",
    "160.0 MB",
    "250.0 MB",
    "Not reported",
    "Client storage · this device",
    "Observability settings and remediation are managed by AI via /matrix:perf and Matrix CLI/MCP.",
  ])
    assert.ok(html.includes(value), value);
  // Vela maintains the UI log store, and Matrix does not know its evictions.
  assert.equal((html.match(/Evicted segments/g) ?? []).length, 1);
  assert.equal((html.match(/Maintenance runs/g) ?? []).length, 2);
  assert.doesNotMatch(html, /<button\b/);
  noMutation(html);
});
