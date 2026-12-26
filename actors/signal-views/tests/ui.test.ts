import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { run } from "./sample";
const code = "network.http_failed";
const row = { code, domain: "network", level: "critical", count: 1, latest_ms: 200 };
const anomaly = {
  code,
  level: "error",
  domain: "network",
  ts_ms: 80,
  surface: "desktop",
  build: "main-v1",
  trace_id: "s:fixture",
};
const query = {
  window: {
    window: "custom",
    canonical: "custom",
    from_ms: 50,
    to_ms: 300,
    duration_ms: 250,
    bucket_ms: 250,
    source: "range",
  },
  filters: {
    domain: null,
    level: null,
    code: null,
    code_prefix: null,
    trace_id: null,
    build: null,
    surface: null,
  },
  limit: 30,
};

test("an_owner_sees_only_own_anomalies after the Rust scope cut", () => {
  const ws = { ...row, code: "network.anomaly.ws_error", level: "warning", latest_ms: 80 };
  const transcript = {
    ...row,
    code: "transcript.viewport_restore.offset_fallback",
    domain: "transcript",
    level: "warning",
    latest_ms: 70,
  };
  assertEquals(run({ tag: "ui", rows: [transcript, row, ws] }).value, {
    anomaly_rollups: [ws, row, transcript],
    omitted_anomaly_rollups: 0,
  });
  const everyone = run({
    tag: "ui",
    rows: [transcript, row, ws, { ...row, latest_ms: 65, level: "warning" }],
  });
  assert(everyone.tag === "ui");
  assertEquals(everyone.value.anomaly_rollups[0], { ...row, count: 2 });
  const result = run({
    tag: "find",
    items: [anomaly],
    oldest_record_ms: 65,
    retention_limited: true,
    truncated: false,
    issues: [],
    omitted_items: 1,
  });
  assertEquals(result.value, {
    rows: [
      {
        code,
        domain: "network",
        level: "error",
        type: "anomaly",
        at_ms: 80,
        surface: "desktop",
        build: "main-v1",
        evidence_ref: "at:80",
        trace_id: null,
      },
    ],
    coverage: {
      scan: "complete",
      population: "incomplete",
      clock: "emitter_unaligned",
      retained_from_ms: 65,
      retained_to_ms: null,
      issues: ["requested_window_precedes_retained_evidence"],
    },
    omitted: 1,
    can_continue: false,
  });
});

test("an incomplete scan has no cursor, response trimming preserves the correct frontier", () => {
  const items = Array.from({ length: 30 }, () => ({ ...anomaly, summary: "z".repeat(512) }));
  const cursors = items.map((_, i) => "opaque" + i);
  const input = {
    tag: "anomaly_page",
    resolved_query: query,
    items,
    cursors,
    oldest_record_ms: 1,
    issues: [],
    truncated: false,
    omitted_items: 1,
  };
  for (const truncated of [true, false]) {
    const reply = run({ ...input, truncated });
    assert(reply.tag === "anomaly_page");
    const page = reply.value;
    assert(page.truncated && page.items.length < 30 && page.items.length > 0);
    assertEquals(page.next_cursor, truncated ? null : cursors[page.items.length - 1]);
    assertEquals(page.issues, ["response_budget_exhausted"]);
    assertEquals(page.omitted_items + page.items.length, 31);
  }
});

test("analytical_historical_incidents_report_the_bounded_ledger_floor_separately", () => {
  const facts = { from_ms: 50, to_ms: 300, floor_inside_window: true };
  assertEquals(run({ ...facts, tag: "incidents", rows: [] }).value, {
    runtime_incidents_truncated: true,
    omitted_runtime_incidents: 0,
    runtime_incidents: [],
  });
  const incident = {
    occurred_at_ms: 300,
    classification: "fixture",
    severity: "warn",
    state: "active",
    summary: "historical incident",
    session_id: null,
    trace_id: null,
  };
  const report = run({
    ...facts,
    tag: "incidents",
    rows: Array.from({ length: 12 }, () => incident),
  });
  assert(report.tag === "incidents");
  assertEquals(
    [report.value.runtime_incidents.length, report.value.omitted_runtime_incidents],
    [10, 2],
  );
  const hit = { code: "runtime_incident", severity: "warn", session_id: null };
  const result = run({
    ...facts,
    tag: "journal",
    code: null,
    rows: [
      { ...hit, at_ms: 300 },
      { ...hit, at_ms: 50 },
    ],
  });
  assert(result.tag === "journal");
  assertEquals(result.value.rows, [
    {
      type: "incident",
      code: hit.code,
      at_ms: 50,
      level: "warning",
      session_id: null,
      evidence_ref: "at:50",
    },
  ]);
  assertEquals(result.value.coverage.issues, ["incident_ledger_window_truncated"]);
  assert(!result.value.can_continue);
});
