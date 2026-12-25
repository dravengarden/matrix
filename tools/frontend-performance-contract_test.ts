import { test } from "bun:test";
import {
  authStatusFromJson,
  hasMainThreadStallCapability,
  hasUiResponseCapability,
} from "../web/src/auth/authTypes";

import type {
  PerformanceOperation,
  PerformanceOperationDefinition,
} from "../web/src/services/performanceMonitor.ts";
import {
  createPerformanceMonitor,
  recordMainThreadStall,
  routeObservedStalls,
  performanceBounds,
  performanceOperations,
} from "../web/src/services/performanceMonitor.ts";
import { buildComparisonPolicy, performanceReport } from "./frontend-performance-report.ts";
import { assertEquals, assert } from "./test-assert.ts";

const root = new URL("../", import.meta.url);
const read = (path: string) => Bun.file(new URL(path, root)).text();

const fixtures: Record<string, { registration: string; source: string }> = {
  "desktop-viewport": {
    registration: "tools/cdp-browser-conformance.ts",
    source: "web/src/desktopViewportBrowserConformance.tsx",
  },
  "mobile-session-switch": {
    registration: "tools/cdp-browser-conformance.ts",
    source: "web/src/desktopViewportBrowserConformance.tsx",
  },
  "desktop-performance-ab": {
    registration: "justfile",
    source: "tools/desktop-performance-ab.ts",
  },
};

async function controllerOperations(): Promise<Map<string, string[]>> {
  const rust = await read("src/otlp.rs");
  const allowed = rust.slice(
    rust.indexOf("fn performance_milestones("),
    rust.indexOf("fn sanitize_histogram("),
  );
  const constants = new Map(
    [...rust.matchAll(/const ([A-Z_]+): &str\s*=\s*"([^"]+)";/g)].map(([, name, metric]) => [
      name,
      metric,
    ]),
  );
  return new Map(
    [...allowed.matchAll(/("[^"]+"|[A-Z_]+)\s*=>\s*\{?\s*Some\(&\[([^\]]+)\]\)/g)].map(
      ([, arm, labels]) => {
        const metric = arm!.startsWith('"') ? arm!.slice(1, -1) : constants.get(arm);
        assert(metric, `Unresolved Controller performance instrument ${arm}`);
        return [metric, [...labels!.matchAll(/"([^"]+)"/g)].map(([, label]) => label!).sort()];
      },
    ),
  );
}

function evidenceFor(metric: string) {
  return {
    schema: "cowboy.logs.report/v1",
    sources_complete: true,
    results: [
      {
        result: {
          schema: "cowboy.logs.page/v1",
          next_cursor: null,
          coverage: { issues: [], truncated: false },
          items: [
            {
              signal: "metrics",
              event: metric,
              attributes: {
                platform: "web",
                surface: "desktop",
                engine: "blink",
                build: "cowboy-v1796290000000",
                milestone: "end",
                outcome: "completed",
                ...(metric === performanceOperations["ui.response"].metric
                  ? { kind: "overlay", trigger: "key" }
                  : {}),
                page: "b".repeat(32),
                sequence: 1,
                begun: 1,
                begun_before: 0,
                ended: 1,
                dropped_active: 0,
                dropped_active_before: 0,
                dropped_buffer: 0,
                dropped_buffer_before: 0,
                pending: 0,
                pending_before: 0,
              },
              metric: {
                name: metric,
                unit: "s",
                histogram: {
                  aggregationTemporality: 1,
                  dataPoints: [
                    {
                      count: "1",
                      explicitBounds: performanceBounds,
                      bucketCounts: [1, ...performanceBounds.map(() => 0)],
                    },
                  ],
                },
              },
            },
          ],
        },
      },
    ],
  };
}

test("each frontend operation is documented, admitted, reported and exercised by a browser fixture", async () => {
  const [docs, controller] = await Promise.all([
    read("docs/client-opentelemetry.md"),
    controllerOperations(),
  ]);
  const registry = Object.entries(performanceOperations) as [
    PerformanceOperation,
    PerformanceOperationDefinition,
  ][];
  assertEquals([...controller.keys()].sort(), registry.map(([, entry]) => entry.metric).sort());
  for (const [operation, entry] of registry) {
    const row = docs.split("\n").find((line) => line.startsWith(`| \`${operation}\` |`));
    assert(row, `Missing operation row for ${operation}`);
    const caseNames = [
      ...row
        .split("|")
        .at(-2)!
        .matchAll(/`([a-z-]+)`/g),
    ].map((match) => match[1]!);
    assert(caseNames.length > 0, `Missing a browser fixture for ${operation}`);
    for (const name of caseNames) {
      const fixture = fixtures[name];
      assert(fixture, `Unknown browser fixture ${name}`);
      const [registration, source] = await Promise.all([
        read(fixture.registration),
        read(fixture.source),
      ]);
      assert(registration.includes(name), `Unregistered browser fixture ${name}`);
      assert(
        source.includes(operation) || source.includes(operation.replaceAll(".", "_")),
        `${name} does not exercise ${operation}`,
      );
    }
    assertEquals(
      controller.get(entry.metric),
      [
        "end",
        ...Object.values(entry.milestones),
        ...Object.values(entry.intervalsToEnd ?? {}),
      ].sort(),
    );
    const rows = await performanceReport(
      async () => evidenceFor(entry.metric),
      1000,
      2000,
      operation,
    );
    assertEquals(rows[1]?.code, `${operation.replaceAll(".", "_")}.histogram`);
    assertEquals(rows[1]?.fields.samples, 1);
    if (operation === "ui.response") {
      assertEquals(rows[1]?.fields.kind, "overlay");
      assertEquals(rows[1]?.fields.trigger, "key");
    }
  }
});

test("the Clio native golden fixture matches the reference report's population, dedup and percentiles", async () => {
  const fixture = await Bun.file(
    new URL("contracts/frontend-performance-report.fixture.json", root),
  ).json();
  const expected = fixture.expected as Record<string, unknown>[];
  const actual: Record<string, unknown>[] = [];
  for (const operation of Object.keys(performanceOperations) as PerformanceOperation[]) {
    const metric = performanceOperations[operation].metric;
    const items = fixture.items.filter((item: { event: string }) => item.event === metric);
    if (items.length === 0) continue;
    const rows = await performanceReport(
      async () => ({
        schema: "cowboy.logs.report/v1",
        sources_complete: true,
        results: [
          {
            result: {
              schema: "cowboy.logs.page/v1",
              next_cursor: null,
              coverage: { issues: [], truncated: false },
              items,
            },
          },
        ],
      }),
      fixture.from_ms,
      fixture.to_ms,
      operation,
    );
    assertEquals(rows[0]?.fields.local_query_complete, true);
    for (const { fields } of rows.slice(1)) {
      actual.push({
        operation,
        milestone: fields.milestone,
        platform: fields.platform,
        surface: fields.surface,
        engine: fields.engine,
        build: fields.build,
        source: fields.source,
        outcome: fields.outcome,
        sample_count: fields.samples,
        delivery_ratio: fields.client_coverage,
        p50_upper_ms: fields.p50_upper_bound_ms,
        p95_upper_ms: fields.p95_upper_bound_ms,
      });
    }
  }
  const key = (row: Record<string, unknown>) =>
    [
      row.operation,
      row.milestone,
      row.platform,
      row.surface,
      row.engine,
      row.build,
      row.source,
      row.outcome,
    ].join("/");
  assertEquals(
    actual.sort((a, b) => key(a).localeCompare(key(b))),
    expected.sort((a, b) => key(a).localeCompare(key(b))),
  );
});

test("the optional stall capability is live and principal-bound, and observed durations keep their phase", () => {
  const registration = { enabled: false, mode: "disabled", accepts_registration: false };
  const me = { account: "fixture", user_id: "fixture-user", role: "operator" };
  const base = { registration, me, frontend_performance_scope: "desktop-blink" };
  try {
    assertEquals(authStatusFromJson(base)?.frontend_performance_capabilities, undefined);
    assert(!hasMainThreadStallCapability(me.user_id));
    assertEquals(
      authStatusFromJson({ ...base, frontend_performance_capabilities: ["main_thread_stall_v1"] })
        ?.frontend_performance_capabilities,
      ["main_thread_stall_v1"],
    );
    assert(hasMainThreadStallCapability(me.user_id));
    assert(!hasMainThreadStallCapability("other"));
    assert(!hasUiResponseCapability(me.user_id));
    authStatusFromJson({
      ...base,
      frontend_performance_capabilities: ["main_thread_stall_v1", "ui_response_v1"],
    });
    assert(hasUiResponseCapability(me.user_id));
    assert(!hasUiResponseCapability("other"));
    authStatusFromJson({
      ...base,
      frontend_performance_scope: "off",
      frontend_performance_capabilities: ["main_thread_stall_v1"],
    });
    assert(!hasMainThreadStallCapability(me.user_id));
    authStatusFromJson({ ...base, frontend_performance_capabilities: ["main_thread_stall_v1", 1] });
    assert(!hasMainThreadStallCapability(me.user_id));
    const monitor = createPerformanceMonitor(() => 0);
    recordMainThreadStall(monitor, 9999, 80);
    recordMainThreadStall(monitor, 10000, 550);
    recordMainThreadStall(monitor, 10000, 49);
    const { samples } = monitor.drain();
    assertEquals(
      samples.map((sample) => [sample.operation, sample.milestones, sample.durationMs]),
      [
        ["main_thread_stall", { boot: 80 }, 80],
        ["main_thread_stall", { active: 550 }, 550],
      ],
    );
  } finally {
    authStatusFromJson(undefined);
  }
});

test("shared production threshold edges are admitted histogram bounds and Lab IDs are complete", async () => {
  const contract = await Bun.file(
    new URL("contracts/frontend-performance-budgets.json", root),
  ).json();
  assertEquals(contract.production.min_samples, 20);
  assertEquals(contract.production.min_delivery_ratio, 0.8);
  const edges = new Set(performanceBounds.map((bound) => bound * 1000));
  const registry = performanceOperations as Record<string, PerformanceOperationDefinition>;
  assertEquals(contract.production.population, { surface: "desktop", engine: "blink" });
  assertEquals(
    contract.production.webkit_cohorts.map((cohort: { population: unknown }) => cohort.population),
    ["desktop", "mobile", "tablet"].map((surface) => ({ surface, engine: "webkit" })),
  );
  assertEquals(contract.production.build_comparison, buildComparisonPolicy);
  for (const edge of buildComparisonPolicy.over_ms) assert(edges.has(edge));
  const webkit = contract.production.webkit_cohorts.flatMap(
    (cohort: { duration_slos: unknown[] }) => cohort.duration_slos,
  );
  for (const budget of webkit) {
    assert(budget.pass_p95_ms <= budget.breach_p95_ms, `${budget.id} hides its target`);
    if (budget.operation === "main_thread_stall") {
      assertEquals([budget.recurring_over_ms, budget.recurring_count], [500, 2]);
    }
  }
  for (const budget of [...contract.production.duration_slos, ...webkit]) {
    const definition = registry[budget.operation];
    assert(definition, budget.operation);
    assert(
      [
        "end",
        ...Object.values(definition.milestones),
        ...Object.values(definition.intervalsToEnd ?? {}),
      ].includes(budget.milestone),
    );
    for (const edge of [
      budget.pass_p95_ms,
      budget.warn_p95_ms,
      budget.breach_p95_ms,
      budget.recurring_over_ms,
    ]) {
      assert(edge == null || edges.has(edge), `Non-histogram budget edge ${edge}`);
    }
  }
  assertEquals(contract.lab.sessions, 500);
  assertEquals(contract.lab.trials, 5);
  assertEquals(
    contract.lab.scenarios.map((scenario: { id: string }) => scenario.id),
    Array.from({ length: 10 }, (_, index) => `PERF-LAB-${String(index + 1).padStart(2, "0")}`),
  );
});

test("stall observers keep the legacy duration/count exactly when local capture is inactive", () => {
  const entries = [
    { startTime: 1000, duration: 80 },
    { startTime: 10000, duration: 501 },
  ];
  const legacy: [string, number][] = [];
  const reported: [number, number][] = [];
  const reportLegacy = (name: string, value: number) => {
    legacy.push([name, value]);
  };
  routeObservedStalls(entries, () => false, reportLegacy);
  assertEquals(legacy, [
    ["long_task_duration_ms", 80],
    ["long_task_duration_ms", 501],
    ["long_task_count", 2],
  ]);
  legacy.length = 0;
  routeObservedStalls(
    entries,
    (at, duration) => {
      reported.push([at, duration]);
      return true;
    },
    reportLegacy,
  );
  assertEquals(reported, [
    [1000, 80],
    [10000, 501],
  ]);
  assertEquals(legacy, []);
});
