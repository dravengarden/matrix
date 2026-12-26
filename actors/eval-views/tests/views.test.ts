import { check } from "./check";
import recorded from "./recorded.json";
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, Refusal } from "../contract.generated";
import { view } from "../rules";
import worker from "../worker";
const day = 86400000;
const metric = { id: "evals-cache/cache_hit_ratio", statistic: "proportion", min_units: 2 };
const base = { remaining: 262144, metric };
const window = { from_ms: day, to_ms: 2 * day };
const series = { ...base, tag: "metric", window, step: day, watermark: day, by: true };
// The fake Vela in query/tests.rs drops every third turn. The cache_write
// measure is absent, and cache_read also occurs in the denominator.
function turns(n: number, side?: number) {
  const units = Array.from({ length: n }, (_, key) => ({
    key,
    numerator: key % 3 === 0 ? 3 : 1,
    denominator: 4,
  })).filter((u) => u.key % 3 !== 2 && (side === undefined || u.key % 2 === side));
  return { units, events: units.length * 2, missing: units.length };
}
function totalOf(cell: unknown, excluded = 0) {
  return { cell, excluded };
}
function answer(fact: unknown) {
  const input = decodeCommand({ nowMs: day + 1, facts: [fact] });
  assert(!(input instanceof Refusal));
  const result = view(input);
  assert(!(result instanceof Refusal));
  return result;
}
test("cache metric by provider matches the 12-turn Rust fixture", () => {
  const groups = ["codex", "claude"].map((value, i) => ({
    value,
    buckets: [{ at: day, cell: turns(12, i) }],
  }));
  const r = answer({ ...series, total: totalOf(turns(12)), groups });
  assert(r.tag === "metric");
  const { summary, series: lines } = r.value;
  assertEquals(
    [summary.estimate, summary.n_units, summary.n_events, summary.excluded.measure_absent],
    [0.5, 8, 16, 8],
  );
  assertEquals(
    lines.map((l) => [l.stratum, l.points[0]?.partial, l.points[0]?.estimate]),
    [
      ["claude", true, 0.5],
      ["codex", true, 0.5],
    ],
  );
  assertEquals(r.value.distribution, null);
});
test("hourly means leave empty hours open and count eligible sessions once", () => {
  const hour = 3600000;
  const cell = { ...turns(12), events: 8, missing: 0 };
  const r = answer({
    ...series,
    metric: { ...metric, statistic: "mean_per_unit" },
    step: hour,
    window: { from_ms: 0, to_ms: 2 * hour },
    total: totalOf(cell),
    by: false,
    groups: [{ value: null, buckets: [{ at: hour, cell }] }],
  });
  assert(r.tag === "metric");
  const points = r.value.series[0]?.points;
  assertEquals(points?.[0]?.ci_unavailable, "no_exposure");
  assertEquals(points?.[1]?.estimate, 2);
  assertEquals(points?.[1]?.ci?.length, 2);
  assertEquals(r.value.summary.n_events, 8);
});
test("paired sessions include covariance, disjoint providers share none", () => {
  for (const [a, b, count] of [
    [turns(12), turns(12), 8],
    [turns(12, 0), turns(12, 1), 0],
  ]) {
    const r = answer({ ...base, tag: "compare", a: totalOf(a), b: totalOf(b) });
    assert(r.tag === "compare");
    assertEquals(r.value.shared_units, count);
    assertEquals(r.value.difference.estimate, 0);
    assertEquals(r.value.observational, true);
    if (count === 8) assertEquals(r.value.difference.ci, [0, 0]);
    else assert((r.value.difference.ci?.[1] ?? 0) > 0);
  }
});
test("overview compares both windows and reports installation coverage", () => {
  const score = {
    metric,
    domain: "cache",
    version: 1,
    role: "driver",
    unit: "ratio",
    direction: "higher_is_better",
    lifecycle: "active",
    current: totalOf(turns(21)),
    previous: totalOf(turns(21)),
    updated: [day - 4],
    sparkline: [{ at: day, cell: turns(21) }],
  };
  const r = answer({
    tag: "overview",
    remaining: 262144,
    watermark: day,
    previous: { from_ms: 0, to_ms: day },
    emitted: 9,
    dropped: 1,
    scores: [score, { ...score, previous: totalOf(turns(0)) }],
  });
  assert(r.tag === "overview");
  const rows = r.value.domains[0]?.metrics;
  const hit = rows?.[0];
  assertEquals(
    [
      hit?.estimate,
      hit?.n_units,
      hit?.delta?.estimate,
      hit?.coverage.projector_lag_ms,
      hit?.coverage.capture_drop_rate,
      hit?.sparkline?.[0]?.partial,
    ],
    [0.5, 14, 0, 5, 0.1, true],
  );
  assertEquals(rows?.[1]?.delta_unavailable, "no_exposure");
});
test("drilldown excess share orders worse strata first", () => {
  const strata = [3, 1].map((n) => ({
    value: String(n),
    cell: { ...turns(12), units: turns(12).units.map((u) => ({ ...u, numerator: n })) },
  }));
  const r = answer({ ...base, tag: "drilldown", strata, direction: "higher_is_better" });
  assert(r.tag === "drilldown");
  assertEquals(
    r.value.rows.map((row) => [row.value, row.excess_share, row.shrunk_unavailable]),
    [
      ["1", 1, "eb_unsupported"],
      ["3", 0, "eb_unsupported"],
    ],
  );
});
test("health never needs a projector cursor", () => {
  const lanes = [
    [3, 1],
    [1, 0],
  ].map(([emitted, dropped]) => ({
    lane: "capture",
    family: null,
    emitted,
    dropped,
    lag_ms: null,
  }));
  const r = answer({
    tag: "health",
    lanes,
    projectors: [
      { family: "turn", updated_at_ms: day, rows_projected: 3, last_error_code: "source_decode" },
    ],
    oldest: null,
    emitted: 5,
    dropped: 2,
  });
  assert(r.tag === "health");
  assertEquals(r.value.capture, {
    emitted_total: 5,
    dropped_total: 2,
    emitted_24h: 4,
    dropped_24h: 1,
  });
  assertEquals(r.value.projectors, [
    { family: "turn", cursor_age_ms: 1, rows_projected: 3, last_error_code: "source_decode" },
  ]);
  assertEquals(r.value.lanes_24h, [
    { lane: "capture", family: null, emitted: 4, dropped: 1, lag_ms_p95: null },
  ]);
});
test("log2 distribution and exhausted bootstrap budget", () => {
  const units = [0, 3].map((bits, key) => ({
    key,
    bins: [{ bits, count: 2 }],
    numerator: 0,
    denominator: 0,
  }));
  const total = { units, events: 4, missing: 0, seed: { lo: 2, hi: 3 } };
  const fact = {
    ...series,
    total: totalOf(total),
    metric: { ...metric, statistic: "quantile", quantile: 95, scale: 100 },
    distribution: "ms",
  };
  const r = answer(fact);
  assert(r.tag === "metric");
  assertEquals(r.value.distribution?.ecdf, [
    { upper: 0, p: 0.5 },
    { upper: 7, p: 1 },
  ]);
  assertEquals(r.value.budget.points, 2);
  const spent = answer({ ...fact, remaining: 1 });
  assert(spent.tag === "metric");
  assertEquals(spent.value.summary.ci_unavailable, "budget_exhausted");
  assertEquals(spent.value.summary.estimate, null);
  assertEquals(spent.value.budget.exhausted, [metric.id]);
});
test("the other line merges incarnations, not per-stratum averages", () => {
  const groups = Array.from({ length: 10 }, (_, i) => ({
    value: String(i),
    buckets: [{ at: day, cell: turns(12) }],
  }));
  const r = answer({ ...series, total: totalOf(turns(12)), groups });
  assert(r.tag === "metric");
  const other = r.value.series[8];
  assertEquals(
    [other?.stratum, other?.points[0]?.n_units, other?.points[0]?.estimate],
    ["other", 8, 0.5],
  );
});
test("worker accepts a fractional answer but rejects bad facts and replay of a measurement", async () => {
  const fact = { ...series, total: totalOf(turns(12)) };
  const request = (facts: readonly unknown[], path = "view") =>
    worker.fetch(
      new Request("https://view.invalid/" + path, {
        method: "POST",
        body: JSON.stringify({ nowMs: day, facts }),
      }),
    );
  const result = await request([fact]);
  assertEquals(result.status, 200);
  assert((await result.text()).includes('"estimate":0.5'));
  for (const bad of [
    [fact, fact],
    [{ ...fact, step: 0 }],
    [{ ...fact, step: 0.5 }],
    [{ ...fact, total: totalOf({ ...turns(12), units: [...turns(12).units, ...turns(12).units] }) }],
    [{ ...fact, owner: "private" }],
  ])
    assertEquals((await request(bad)).status, 422);
  assertEquals((await request(["x".repeat(1048576)])).status, 413);
  assertEquals((await request([fact], "transition")).status, 422);
});
test("control limits require 14 baseline days and signal an outlier", () => {
  const previous = Array.from({ length: 14 }, (_, i) => ({
    at: i * day,
    cell: { ...turns(12), units: turns(12).units.map((u) => ({ ...u, numerator: 1 + (i % 2) })) },
  }));
  const control = {
    baseline: { from_ms: 0, to_ms: 14 * day },
    previous,
    current: [
      {
        at: 14 * day,
        cell: { ...turns(12), units: turns(12).units.map((u) => ({ ...u, numerator: 8 })) },
      },
    ],
  };
  const query = { ...series, metric: { ...metric, statistic: "ratio" }, total: totalOf(turns(12)), control };
  const full = answer(query);
  assert(full.tag === "metric");
  assertEquals(full.value.control?.method, "xmr");
  assertEquals(full.value.control?.points[0]?.signal, true);
  const short = answer({ ...query, control: { ...control, previous: previous.slice(1) } });
  assert(short.tag === "metric");
  assertEquals(short.value.control_unavailable, "short_baseline");
});
test("missing spark buckets stay in the grid and absent totals consume no bootstrap", () => {
  const score = {
    metric,
    domain: "cache",
    version: 1,
    role: "driver",
    unit: "ratio",
    direction: "higher_is_better",
    lifecycle: "active",
    current: totalOf(null, 17),
    previous: totalOf(turns(12), 3),
    updated: [],
    sparkline: [],
  };
  const r = answer({
    tag: "overview",
    remaining: 0,
    watermark: 0,
    previous: { from_ms: 0, to_ms: 14 * day },
    emitted: 0,
    dropped: 0,
    scores: [score],
  });
  assert(r.tag === "overview");
  const row = r.value.domains[0]?.metrics[0];
  assertEquals(row?.sparkline?.length, 7);
  assertEquals(row?.excluded, { no_session_identity: 17, measure_absent: 0 });
  assertEquals(row?.coverage.excluded_facts, 17);
  assertEquals(r.value.budget, { points: 0, exhausted: [metric.id] });
});

test("the four Rust query projections agree field for field", () => {
  const at = 1798243200000;
  const groups = ["codex", "claude"].map((value, i) => ({
    value,
    buckets: [{ at, cell: turns(12, i) }],
  }));
  const result = answer({
    ...series,
    total: totalOf(turns(12)),
    groups,
    window: { from_ms: at, to_ms: at + day },
  });
  assert(result.tag === "metric");
  check({ series: result.value.series, summary: result.value.summary }, recorded.metric, "metric");
  const paired = answer({ ...base, tag: "compare", a: totalOf(turns(12, 0)), b: totalOf(turns(12, 1)) });
  assert(paired.tag === "compare");
  const { a, b, difference, relative, shared_units, observational } = paired.value;
  check({ a, b, difference, relative, shared_units, observational }, recorded.compare, "compare");
  const strata = groups.map(({ value }, i) => ({ value, cell: turns(12, i) }));
  const drill = answer({ ...base, tag: "drilldown", strata, direction: "higher_is_better" });
  assert(drill.tag === "drilldown");
  check(drill.value.rows, recorded.drill, "drilldown");
  const score = {
    metric,
    domain: "cache",
    version: 1,
    role: "driver",
    unit: "ratio",
    direction: "higher_is_better",
    lifecycle: "active",
    current: totalOf(turns(21)),
    previous: totalOf(turns(21)),
    updated: [day - 4],
  };
  const overview = answer({
    tag: "overview",
    remaining: 262144,
    watermark: day,
    previous: { from_ms: at - 13 * day, to_ms: at - 6 * day },
    emitted: 0,
    dropped: 0,
    scores: [score],
  });
  assert(overview.tag === "overview");
  check(overview.value.domains[0]?.metrics[0], recorded.score, "overview");
});

test("exhausted totals retain each window's session exclusions", () => {
  const measured = answer({ ...series, total: totalOf(null, 11) });
  assert(measured.tag === "metric");
  assertEquals(measured.value.summary.ci_unavailable, "budget_exhausted");
  assertEquals(measured.value.summary.excluded, { no_session_identity: 11, measure_absent: 0 });
  const paired = answer({ ...base, tag: "compare", a: totalOf(null, 7), b: totalOf(null, 13) });
  assert(paired.tag === "compare");
  assertEquals(paired.value.a.excluded, { no_session_identity: 7, measure_absent: 0 });
  assertEquals(paired.value.b.excluded, { no_session_identity: 13, measure_absent: 0 });
  assertEquals(paired.value.budget, { points: 0, exhausted: [metric.id] });
});
