import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import fixture from "../../../contracts/frontend-performance-report.fixture.json";
import contract from "../../../contracts/frontend-performance-budgets.json";
import budgets from "../budgets";
import { run } from "./sample";
import { decodeCommand, decodeRatio, Refusal } from "../contract.generated";
import worker from "../worker";

const filters = {
  operation: [],
  surface: [],
  engine: [],
  milestone: [],
  budget_status: [],
  build: [],
};
const day = 86_400_000;
const sampleBuild = fixture.expected[0]?.build;
assert(sampleBuild !== undefined);
const buildPrefix = sampleBuild.replace(/[0-9]+$/, "");
const points = fixture.items.map(({ observed_ms, attributes, metric, event }) => {
  const { platform, surface, engine, build, source, milestone, outcome, page, ...batch } =
    attributes;
  const histogram = metric.histogram.dataPoints[0];
  assert(histogram !== undefined);
  return {
    at: observed_ms,
    labels: {
      platform,
      surface,
      engine,
      build,
      source,
      milestone,
      outcome,
      operation: event.includes("main_thread_stall") ? "main_thread_stall" : "session.switch",
    },
    buckets: histogram.bucketCounts.map(Number),
    delivery: { ...batch, page: page.charCodeAt(0) },
  };
});
const window = {
  from_ms: fixture.from_ms,
  to_ms: fixture.to_ms,
  points,
  issues: [],
  operation_issues: {},
  truncated: false,
};
const request = { tag: "overview", window, filters, bucket_ms: 3_600_000, include_trends: true };

function report(input: unknown) {
  const answer = run(input);
  assert(answer.tag === "overview");
  return answer.value;
}

test("budget snapshot matches the Rust production contract", () => {
  const { advisories: _, ...production } = contract.production;
  assertEquals(budgets, production);
});

test("golden_parity_with_frontend_performance_report including retries and delivery fractions", () => {
  const result = report(request);
  assertEquals(result.issues, []);
  assertEquals(result.slo_rows.length, fixture.expected.length);
  for (const expected of fixture.expected) {
    const { sample_count, delivery_ratio, p50_upper_ms, p95_upper_ms, ...labels } = expected;
    const row = result.slo_rows.find((r) =>
      Object.entries(r.labels).every(([k, v]) =>
        Object.entries(labels).some(([name, value]) => k === name && v === value),
      ),
    );
    assert(row !== undefined);
    assertEquals(row.labels, labels);
    assertEquals(
      [row.sample_count, row.delivery_ratio, row.p50_upper_ms, row.p95_upper_ms],
      [sample_count, delivery_ratio, p50_upper_ms, p95_upper_ms],
    );
    assertEquals(row.coverage_status, "valid");
    assertEquals(
      row.trend?.reduce((s, p) => s + p.count, 0),
      row.sample_count,
    );
    if (labels.milestone === "first_screen" || labels.milestone === "active")
      assertEquals(row.budget_status, "breach");
    if (labels.outcome === "timeout" || labels.engine === "webkit")
      assertEquals(row.budget_status, "observed");
  }
  assert(!JSON.stringify(result).includes("delivery_key"));
});

test("an exhausted operation budget preserves other operations' p95 and verdict", () => {
  const result = report({
    ...request,
    window: {
      ...window,
      truncated: true,
      operation_issues: { main_thread_stall: ["operation_record_budget_exhausted"] },
    },
  });
  assert(result.truncated);
  const stall = result.slo_rows.find((r) => r.labels.milestone === "active");
  assertEquals([stall?.coverage_status, stall?.p95_upper_ms], ["incomplete", null]);
  const screen = result.slo_rows.find((r) => r.labels.milestone === "first_screen");
  assertEquals(
    [screen?.coverage_status, screen?.p95_upper_ms, screen?.budget_status],
    ["valid", 200, "breach"],
  );
});

test("build_comparison_flags_the_24_december_builds_and_no_ordinary_one", () => {
  for (const group of fixture.build_comparison) {
    for (const expected of group.expected) {
      const to_ms = Number(expected.day.slice(-2)) * day;
      const rows = group.days.map((row) => ({
        labels: { ...group.labels, build: buildPrefix + row.build },
        at: Number(row.day.slice(-2)) * day - 1,
        buckets: row.bucket_counts.split(",").map(Number),
      }));
      const view = report({
        ...request,
        window: { ...window, from_ms: 0, to_ms, points: rows },
        include_trends: false,
        bucket_ms: day,
      });
      const { from_ms, ...counts } = view.build_comparison;
      assertEquals(from_ms, to_ms - 7 * day);
      assertEquals(counts, expected.counts);
      const actual = view.build_regressions.map((r) => ({
        build: r.labels.build.slice(buildPrefix.length),
        over_ms: r.slower.map((s) => s.over_ms),
      }));
      assertEquals(
        actual.sort((a, b) => Number(a.build) - Number(b.build)),
        expected.regressions,
      );
      for (const row of view.build_regressions)
        for (const s of row.slower) assert(Number.isFinite(s.p_value) && s.p_value <= 0.0001);
    }
  }
});

test("analytical coverage and counts survive filters and candidate caps", () => {
  const all = Array.from({ length: 10 }, (_, i) =>
    points.map((p) => ({
      ...p,
      labels: { ...p.labels, build: buildPrefix + (i + 1) },
      delivery: i === 9 && p.labels.engine === "blink" ? undefined : p.delivery,
    })),
  ).flat();
  const input = {
    ...request,
    include_trends: false,
    window: {
      ...window,
      points: all.map(({ delivery, ...p }) => (delivery === undefined ? p : { ...p, delivery })),
    },
  };
  const first = report(input);
  const selected = report({
    ...input,
    filters: {
      ...filters,
      operation: ["session.switch"],
      build: [buildPrefix + "1"],
      budget_status: ["warn", "breach"],
    },
  });
  assertEquals(first.coverage_status, "incomplete");
  assertEquals(first.matched_slo_rows, 60);
  assertEquals(first.local_query_complete, true);
  assertEquals(first.status_counts, selected.status_counts);
  assertEquals(selected.coverage_status, first.coverage_status);
  assertEquals(selected.slo_rows[0]?.labels.build, buildPrefix + "1");
});

test("conflicting retry suppresses percentiles", () => {
  const row = points.find((p) => p.labels.milestone === "first_screen");
  assert(row !== undefined);
  const conflict = { ...row, buckets: row.buckets.map((n) => n + 1) };
  const result = report({ ...request, window: { ...window, points: [...points, conflict] } });
  assert(result.issues.some((i) => i === "inconsistent_delivery"));
  assert(
    result.slo_rows
      .filter((r) => r.labels.engine === "blink" && r.labels.operation === "session.switch")
      .every((r) => r.p95_upper_ms === null),
  );
});

test("finite answers only, never fractional facts or replay state", async () => {
  for (const n of [Infinity, -Infinity, NaN]) assert(decodeRatio(n) instanceof Refusal);
  const locks = {
    tag: "locks",
    metric: "sqlite.lock.hold.duration",
    stat: "sum",
    complete: true,
    groups: [{ pool: "main", fingerprint: "a", count: 2, sum_ns: 125000000 }],
  };
  const body = { nowMs: 0, facts: [locks] };
  assert(decodeCommand({ ...body, nowMs: 0.5 }) instanceof Refusal);
  const post = (value: unknown) =>
    worker.fetch(
      new Request("https://view.invalid/view", { method: "POST", body: JSON.stringify(value) }),
    );
  const response = await post(body);
  assertEquals(response.status, 200);
  assertEquals(await response.json(), {
    tag: "locks",
    value: [
      {
        metric: locks.metric,
        pool: "main",
        fingerprint: "a",
        sample_count: 2,
        value: 0.125,
        unit: "s",
        rank: 1,
        coverage: "valid",
      },
    ],
  });
  assertEquals(
    (await post({ ...body, facts: [{ ...locks, groups: [{ ...locks.groups[0], sum_ns: 1.5 }] }] }))
      .status,
    422,
  );
  assertEquals((await post({ ...body, owner: "foreign" })).status, 422);
});

const query = {
  tag: "latency",
  kind: "top",
  stat: "p95",
  current: window,
  pilot: true,
  filters,
  metrics: [],
};
function latency(input: unknown) {
  const answer = run(input);
  assert(answer.tag === "latency");
  return answer.value;
}

test("a truncated latency scan cannot prove a p95 breach", () => {
  const result = latency({ ...query, kind: "find", current: { ...window, truncated: true } });
  const screen = result.rows?.find((r) => r.labels.milestone === "first_screen");
  assertEquals(
    [screen?.coverage, screen?.p95_upper_ms, screen?.verdict],
    ["incomplete", null, "incomplete"],
  );
});

test("Trace/Perf ranks, findings, pilot suppression, series and time comparisons", () => {
  const top = latency(query);
  assertEquals(top.kind, "ranks");
  assertEquals(top.rows?.length, fixture.expected.length);
  assertEquals([top.rows?.[0]?.value, top.rows?.[0]?.rank], [750, 1]);
  assertEquals(top.rows?.at(-1)?.rank, null);
  const findings = latency({ ...query, kind: "find" });
  assertEquals(
    findings.rows?.map((r) => r.verdict),
    ["breach", "breach"],
  );
  assertEquals(findings.rows?.[0]?.evidence_ref, "at:" + (window.to_ms - 1));
  const disabled = latency({ ...query, kind: "find", pilot: false });
  assertEquals(disabled.rows, []);
  assertEquals(disabled.coverage.issues, ["frontend_pilot_disabled"]);
  const series = latency({ ...query, kind: "series", stat: "count", step_ms: day });
  assertEquals(series.series?.length, fixture.expected.length);
  assert(!series.can_continue);
  for (const row of series.series ?? []) {
    assertEquals(row.unit, "{event}");
    assertEquals(row.points[0]?.value, row.points[0]?.sample_count);
  }
  const deltas = latency({ ...query, kind: "compare", baseline: window });
  assertEquals(deltas.comparisons?.length, fixture.expected.length);
  assert(deltas.comparisons?.some((d) => d.change === 0));
  const partial = latency({ ...query, kind: "compare", baseline: { ...window, truncated: true } });
  assert(partial.comparisons?.every((d) => d.change === null) === true);
  assertEquals(partial.coverage.issues, ["comparison_incomplete"]);
  assertEquals(latency({ ...query, stat: "sum" }).coverage.issues, ["unsupported_frontend_stat"]);
});

test("retained trace groups use only request-local bindings and newest-first ordering", () => {
  const span = {
    observed_ms: 10,
    start_ns: "1000000",
    end_ns: "3000000",
    duration_ns: "2000000",
    duration_basis: "monotonic",
    clock: "unaligned",
    trace_id: "1".repeat(32),
    span_id: "2".repeat(16),
    parent_span_id: null,
    stage: "worker.prompt",
    role: "worker",
    outcome: "ok",
    machine: "test",
    session_id: "sess-mine",
    agent_no: 1,
    scope: "session",
    group: 0,
    evidence_ref: "span:a",
  };
  const reply = run({
    tag: "spans",
    spans: [
      { row: span, binding: "test-only" },
      { row: { ...span, evidence_ref: "span:c" }, binding: "test-only" },
      { row: { ...span, evidence_ref: "span:b" }, binding: null },
      { row: { ...span, evidence_ref: "span:d", observed_ms: 9 }, binding: "another" },
    ],
  });
  assert(reply.tag === "spans");
  assertEquals(
    reply.value.map((row) => [row.evidence_ref, row.group]),
    [
      ["span:c", 1],
      ["span:b", 2],
      ["span:a", 1],
      ["span:d", 4],
    ],
  );
  assert(!JSON.stringify(reply).includes("test-only"));
});

test("catalog selection and absent_providers_and_unnegotiated_machines_return_coverage_instead_of_data", () => {
  const facts = {
    controller_logs: false,
    frontend_latency: false,
    frontend_pilot_scope: "off",
    ui_anomalies: false,
    incidents: false,
  };
  const catalog = run({
    tag: "catalog",
    population: "operational",
    source: "controller_logs",
    metric_ids: [],
    providers: facts,
  });
  assert(catalog.tag === "catalog");
  assertEquals(catalog.value.rows.length, 9);
  assert(catalog.value.rows.every((r) => !r.available));
  const answer = run({
    tag: "targets",
    machines: ["controller", "test"],
    known: [],
    connected: ["test"],
    inventory: false,
    catalog: false,
    population: "server_resource",
    scan: "unverified",
    reason: null,
    can_continue: true,
  });
  assert(answer.tag === "targets");
  assertEquals(answer.value.providers[1]?.acquisition, "not_installed");
  assertEquals(answer.value.targets[1]?.availability, "unsupported");
  assertEquals(answer.value.coverage?.population, "unavailable");
  assert(!answer.value.allow_cursor);
});

test("low delivery, unknown populations and recurring stalls use production evidence thresholds", () => {
  const sample = points.find((p) => p.labels.milestone === "first_screen");
  assert(sample !== undefined);
  const observed = (
    missing: number,
    over: number,
    engine: string,
    surface: string,
    operation: string,
  ) => {
    const stall = operation === "main_thread_stall";
    const n = stall ? 3 + over : 40;
    const labels = {
      ...sample.labels,
      operation,
      surface,
      engine,
      platform: surface === "desktop" ? "web" : "ios",
      milestone: stall ? "active" : "first_screen",
      source: stall ? "unknown" : "memory",
    };
    const delivery = {
      ...sample.delivery,
      sequence: 1,
      begun_before: 0,
      begun: n + missing,
      ended: n,
    };
    const buckets = Array.from({ length: 22 }, (_, i) =>
      i === 6 ? n - over : i === (stall ? 13 : 8) ? over : 0,
    );
    const p = { ...sample, labels, delivery, buckets };
    const result = report({
      ...request,
      window: { ...window, points: [p, { ...p, labels: { ...labels, milestone: "end" } }] },
    });
    return result.slo_rows.find((row) => row.labels.milestone !== "end");
  };
  assertEquals(observed(60, 6, "blink", "desktop", "session.switch")?.certain_breach, true);
  assertEquals(observed(80, 6, "blink", "desktop", "session.switch")?.budget_status, "incomplete");
  assertEquals(observed(0, 6, "gecko", "desktop", "session.switch")?.budget_status, "observed");
  for (const s of ["mobile", "tablet", "desktop"]) {
    assertEquals(observed(12, 2, "webkit", s, "main_thread_stall")?.budget_status, "breach");
    assertEquals(observed(12, 1, "webkit", s, "main_thread_stall")?.budget_status, "incomplete");
  }
});

test("response caps are separate from RUM, UI and incident coverage", () => {
  const incidents = Array.from({ length: 15 }, () => ({
    occurred_at_ms: window.to_ms,
    classification: "fixture",
    severity: "error",
    state: "active",
    summary: "historical incident",
    session_id: null,
    trace_id: null,
  }));
  const sections = {
    incidents,
    floor_inside_window: true,
    reserved_bytes: 6500,
    anomalies: [],
    ui_anomalies: {
      oldest_record_ms: null,
      retention_limited: false,
      truncated: true,
      issues: ["scan_byte_budget_exhausted"],
    },
  };
  const result = report({ ...request, include_trends: false, sections });
  assertEquals(result.coverage_status, "valid");
  assertEquals(result.local_query_complete, true);
  assertEquals(result.truncated, false);
  assertEquals(result.ui_anomalies, sections.ui_anomalies);
  assert(result.runtime_incidents_truncated);
  assertEquals(result.runtime_incidents.length + result.omitted_runtime_incidents, 15);
  assert(result.response_budget_exhausted);
  assertEquals(result.matched_slo_rows, result.slo_rows.length + result.omitted_slo_rows);
  assert(
    new TextEncoder().encode(JSON.stringify(result)).length + sections.reserved_bytes <= 10240,
  );
});
