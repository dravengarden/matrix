import { test } from "bun:test";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { assert, assertEquals } from "./test-assert.ts";
import { performanceBounds } from "../web/src/services/performanceMonitor.ts";
import {
  buildComparisonPolicy,
  type BuildSamples,
  compareBuilds,
  performanceReport,
  readHistory,
} from "./frontend-performance-report.ts";

const bounds = performanceBounds;
const SESSION_BUILD = "cowboy-v1796290000000";
const buildLabel = (rank: number | string) => `${SESSION_BUILD.slice(0, 8)}${rank}`;
const SWITCH_METRIC = "cowboy.client.performance.session_switch.duration";

function record(
  count: number,
  bucket: number,
  sequence = 1,
  begunBefore = 0,
  begun = begunBefore + count,
  temporality = 1,
) {
  return {
    signal: "metrics",
    event: SWITCH_METRIC,
    attributes: {
      platform: "web",
      surface: "desktop",
      engine: "blink",
      build: SESSION_BUILD,
      source: "network",
      milestone: "end",
      outcome: "completed",
      page: "a".repeat(32),
      sequence,
      begun,
      begun_before: begunBefore,
      ended: begun,
      dropped_active: 0,
      dropped_active_before: 0,
      dropped_buffer: 0,
      dropped_buffer_before: 0,
      pending: 0,
      pending_before: 0,
    },
    metric: {
      name: SWITCH_METRIC,
      unit: "s",
      histogram: {
        aggregationTemporality: temporality,
        dataPoints: [
          {
            count: String(count),
            explicitBounds: bounds,
            bucketCounts: Array.from({ length: bounds.length + 1 }, (_, i) =>
              String(i === bucket ? count : 0),
            ),
          },
        ],
      },
    },
  };
}

function report(items: unknown[], nextCursor: string | null = null, issues: string[] = []) {
  return {
    schema: "cowboy.logs.report/v1",
    sources_complete: true,
    results: [
      {
        result: {
          schema: "cowboy.logs.page/v1",
          items,
          next_cursor: nextCursor,
          coverage: { issues, truncated: nextCursor !== null },
        },
      },
    ],
  };
}

test("merges delta buckets, counts retried points once, and marks the unobserved tail", async () => {
  const first = record(16, 3);
  const second = record(8, 5, 2, 16);
  const rows = await performanceReport(
    async (cursor) => (cursor ? report([first, second]) : report([first], "next")),
    1000,
    2000,
  );
  const coverage = rows[0]!.fields;
  assertEquals([coverage.from_ms, coverage.to_ms, coverage.issues], [1000, 2000, null]);
  assertEquals(coverage.schema_version, 2);
  assertEquals(coverage.local_query_complete, true);
  assertEquals(coverage.client_coverage, 1);
  assertEquals(coverage.histogram_records, 2);
  assertEquals(coverage.unobserved_page_tail, "unknown");
  assertEquals(rows[1]!.fields.surface, "desktop");
  assertEquals(rows[1]!.fields.build, SESSION_BUILD);
  assertEquals(rows[1]!.fields.samples, 24);
  assertEquals(rows[1]!.fields.p50_upper_bound_ms, 33);
  assertEquals(rows[1]!.fields.p95_upper_bound_ms, 75);
});

test("suppresses percentiles for losses, conflicts, incomplete, tiny or overflow-only data", async () => {
  const first = record(16, 3);
  const second = record(8, 5, 2, 16);
  const complete = [first, second];
  for (const read of [
    async () => report([first, record(8, 5, 3, 40)], null),
    async () => report([...complete, record(16, 4)]),
    async () => report(complete, null, ["requested_window_precedes_retained_evidence"]),
    async () => report([first]),
    async () => report([record(16, bounds.length), record(8, bounds.length, 2, 16)]),
    async () => report(complete, "repeating"),
    async () => report([...complete, { ...first, attributes: {} }]),
    async () => report([...complete, record(8, 5, 3, 24, 32, 2)]),
  ]) {
    const rows = await performanceReport(read, 1000, 2000);
    assertEquals(rows[1]!.fields.p95_upper_bound_ms, null);
  }
  const gaps = await performanceReport(
    async () => report([first, record(8, 5, 3, 40)]),
    1000,
    2000,
  );
  assertEquals(gaps[0]!.fields.sequence_gaps, 1);
  assertEquals(gaps[0]!.fields.missing_samples, 24);
});
test("bounds continuation and reports missing sources instead of claiming an empty window", async () => {
  let requests = 0;
  const bounded = await performanceReport(
    async () => report([record(5, 3)], String(++requests)),
    1000,
    2000,
  );
  assertEquals(requests, 64);
  assertEquals(bounded[0].fields.issues, "page_budget_exhausted");
  assertEquals(bounded[1].fields.p95_upper_bound_ms, null);
  const unavailable = await performanceReport(
    async () => {
      throw new Error("invalid source response");
    },
    1000,
    2000,
  );
  assertEquals(unavailable.length, 1);
  assertEquals(unavailable[0].fields.issues, "source_unavailable");
});

interface ComparisonCase {
  name: string;
  labels: Record<string, string>;
  days: { day: string; build: string; bucket_counts: string }[];
  expected: {
    day: string;
    counts: Record<string, number>;
    regressions: { build: string; over_ms: number[] }[];
  }[];
}

const DAY_MS = 86_400_000;
/** The fixture stores only the rank of each build. */
const comparisonCases = async (): Promise<ComparisonCase[]> => {
  const fixture = await Bun.file(
    new URL("../contracts/frontend-performance-report.fixture.json", import.meta.url),
  ).json();
  const cases = fixture.build_comparison as ComparisonCase[];
  for (const { days, expected } of cases) {
    for (const row of [...days, ...expected.flatMap((day) => day.regressions)])
      row.build = buildLabel(row.build);
  }
  return cases;
};

/** The fixture days of one comparison window as one record per build. */
function windowBuilds(entry: ComparisonCase, day: string): BuildSamples[] {
  const builds = new Map<string, BuildSamples>();
  for (const row of entry.days) {
    const age = (Date.parse(day) - Date.parse(row.day)) / DAY_MS;
    if (age < 0 || age >= buildComparisonPolicy.window_days) continue;
    const counts = row.bucket_counts.split(",").map(Number);
    const previous = builds.get(row.build);
    builds.set(row.build, {
      build: row.build,
      buckets: counts.map((count, index) => count + (previous?.buckets[index] ?? 0)),
      current: age === 0 || previous?.current === true,
    });
  }
  return [...builds.values()];
}

test("flags the 24 December builds and keeps ordinary neighbouring builds quiet", async () => {
  for (const entry of await comparisonCases()) {
    for (const { day, counts, regressions } of entry.expected) {
      const found = compareBuilds(windowBuilds(entry, day));
      const count = (status: string) => found.filter((row) => row.status === status).length;
      assertEquals(
        {
          regression: count("regression"),
          no_change_detected: count("no_change_detected"),
          insufficient_evidence: count("insufficient_evidence"),
        },
        counts,
        `${entry.name} ${day}`,
      );
      assertEquals(
        found
          .filter((row) => row.status === "regression")
          .map((row) => ({
            build: row.build,
            over_ms: row.shares.filter((share) => share.regressed).map((share) => share.overMs),
          })),
        regressions,
        `${entry.name} ${day}`,
      );
    }
  }
});

test("small samples and thin baselines are insufficient evidence", () => {
  const samples = (fast: number, slow: number) =>
    performanceBounds.map((_, i) => (i === 5 ? fast : i === 14 ? slow : 0)).concat(0);
  const build = (rank: number, fast: number, slow: number, current = false): BuildSamples => ({
    build: buildLabel(rank),
    buckets: samples(fast, slow),
    current,
  });
  const earlier = [build(1, 40, 0), build(2, 40, 0), build(3, 40, 0)];
  const status = (builds: BuildSamples[]) => compareBuilds(builds).map((row) => row.status);
  assertEquals(status([...earlier, build(4, 10, 10, true)]), ["regression"]);
  // 19 samples, two earlier builds, or fewer than 100 earlier samples.
  assertEquals(status([...earlier, build(4, 9, 10, true)]), ["insufficient_evidence"]);
  assertEquals(status([build(1, 80, 0), build(2, 80, 0), build(4, 10, 10, true)]), [
    "insufficient_evidence",
  ]);
  assertEquals(
    status([...earlier.map((b) => ({ ...b, buckets: samples(30, 0) })), build(4, 10, 10, true)]),
    ["insufficient_evidence"],
  );
  // Four slow samples are too few to name a build.
  assertEquals(status([...earlier, build(4, 16, 4, true)]), ["no_change_detected"]);
  // A second slow build is not measured against the first one.
  assertEquals(status([...earlier, build(4, 10, 10, true), build(5, 10, 10, true)]), [
    "regression",
    "regression",
  ]);
});

test("the daily report compares its day with the archived ones and keeps low delivery visible", async () => {
  const directory = await mkdtemp(join(tmpdir(), "performance-history-"));
  try {
    const from = Date.parse("2026-12-24");
    const day = 13; // The seventh daily report before it is outside the window.
    const archived = (build: number, milestone: string) =>
      JSON.stringify({
        code: "session_switch.histogram",
        fields: {
          platform: "web",
          surface: "desktop",
          engine: "blink",
          build: buildLabel(build),
          source: "network",
          milestone,
          outcome: "completed",
          observed_begun: 100,
          delivered_ends: 100,
          bucket_counts: bounds
            .map((_, i) => (i === 5 ? 100 : 0))
            .concat(0)
            .join(","),
          bucket_upper_bounds_ms: bounds.map((bound) => bound * 1000).join(","),
        },
      });
    const write = (date: number, lines: string[]) =>
      Bun.write(join(directory, `2026-12-${date}.jsonl`), `${lines.join("\n")}\n`);
    await write(day + 4, [archived(9, "end")]);
    await write(day + 5, [archived(1, "end"), archived(1, "a_later_milestone")]);
    await write(day + 9, [archived(2, "end"), archived(3, "end")]);
    const history = await readHistory(directory, from);
    assertEquals([history.days, history.rows.length], [2, 4]);
    assertEquals([...history.issues], ["history_day_unavailable"]);
    // 16 of 24 begun samples arrived in the first batch, all of them slow.
    const items = [record(16, 14), record(8, 14, 3, 40)];
    const rows = await performanceReport(
      async () => report(items),
      from,
      from + DAY_MS,
      "session.switch",
      history,
    );
    const summary = rows.find((row) => row.code === "session_switch.build_comparison_summary");
    assertEquals(
      [summary?.fields.regressions, summary?.fields.history_days, summary?.fields.history_issues],
      [1, 2, "history_day_unavailable"],
    );
    const [regression] = rows.filter((row) => row.code === "session_switch.build_comparison");
    assert(regression);
    assertEquals(regression.level, "warn");
    assertEquals(regression.fields.status, "regression");
    assertEquals(regression.fields.evidence, "incomplete");
    assertEquals(regression.fields.client_coverage, 0.5);
    assertEquals(regression.fields.regressed_over_ms, "200,250,500");
    assertEquals(regression.fields.samples_over, "24,24,24");
    assertEquals(regression.fields.previous_samples_over, "0,0,0");
    assertEquals([regression.fields.previous_builds, regression.fields.previous_samples], [3, 300]);
    // Unreadable rows are named, not silently dropped.
    await write(day + 10, ["{", archived(4, "end").replace("blink", "Blink!")]);
    const damaged = await readHistory(directory, from);
    assert(damaged.issues.has("history_row_incompatible"));
    assertEquals([...(await readHistory(undefined, from)).issues], ["history_not_configured"]);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
