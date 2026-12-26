import {
  makeLabel,
  Refusal,
  type T_Dimensions,
  type T_Locks,
  type T_Query,
  type T_Window,
  type T_Verdict,
} from "./contract.generated";
import { instruments } from "./performance";
import { interval, matches } from "./aggregate";
import { bytes, compare } from "./common";
import { order } from "./histogram";

const operations = [
  "session.switch",
  "ui.response",
  "transcript.scrollback",
  "prompt.input",
  "prompt.long_input",
  "transcript.stream",
  "main_thread_stall",
];

export function locks(f: T_Locks): unknown {
  if (
    !["sqlite.lock.hold.duration", "sqlite.lock.wait.duration"].includes(f.metric) ||
    f.stat === "p95"
  )
    return new Refusal();
  const value = (row: T_Locks["groups"][number]) =>
    f.stat === "count" ? row.count : row.sum_ns / 1e9;
  return [...f.groups]
    .sort((a, b) => {
      const delta = value(b) - value(a);
      if (delta !== 0) return delta;
      return a.pool === b.pool ? compare(a.fingerprint, b.fingerprint) : compare(a.pool, b.pool);
    })
    .map((row, i) => ({
      metric: f.metric,
      pool: row.pool,
      fingerprint: row.fingerprint,
      sample_count: row.count,
      unit: f.stat === "count" ? "{event}" : "s",
      value: value(row),
      rank: f.complete ? i + 1 : null,
      coverage: f.complete ? "valid" : "incomplete",
    }));
}

interface Observation {
  readonly labels: T_Dimensions;
  readonly metric: string;
  readonly coverage: string;
  readonly sample_count: number;
  readonly delivery_ratio: number | null;
  readonly p95_upper_ms: number | null;
  readonly verdict: T_Verdict;
  readonly from_ms: number;
  readonly to_ms: number;
}

function instrument(l: T_Dimensions) {
  return instruments[operations.indexOf(l.operation)];
}

function scan(w: T_Window, q: T_Query, baseline: boolean) {
  const duration = w.to_ms - w.from_ms;
  const step =
    q.kind === "series" ? (q.step_ms ?? Math.max(1, Math.ceil(duration / 12000)) * 1000) : duration;
  if (step <= 0 || duration <= 0 || Math.ceil(duration / step) > 48) return new Refusal();
  let issues = w.issues;
  if (w.truncated) {
    const issue = makeLabel("incomplete_scan");
    if (issue instanceof Refusal) return issue;
    issues = [...issues, issue];
  }
  const f = q.filters;
  const builds = baseline && q.baseline_build !== undefined ? [q.baseline_build] : f.build;
  const points = w.points.filter(
    ({ labels: l }) =>
      matches(builds, l.build) &&
      matches(f.surface, l.surface) &&
      matches(f.engine, l.engine) &&
      matches(q.platform ?? [], l.platform) &&
      matches(q.metrics, instrument(l) ?? ""),
  );
  const rows = new Array<Observation>();
  let omitted = 0;
  let used = 0;
  for (let from: number = w.from_ms; from < w.to_ms; from += step) {
    const to = Math.min(from + step, w.to_ms);
    const result = interval({ ...w, issues, points: points.filter((p) => p.at >= from && p.at < to) });
    if (result instanceof Refusal) return result;
    omitted += result.omitted;
    for (const r of result.rows) {
      const metric = instrument(r.labels);
      if (metric === undefined) continue;
      const off = !baseline && !q.pilot && ["pass", "warn", "breach"].includes(r.budget_status);
      const row: Observation = {
        metric,
        labels: r.labels,
        from_ms: from,
        to_ms: to,
        sample_count: r.sample_count,
        delivery_ratio: r.delivery_ratio,
        p95_upper_ms: w.truncated ? null : r.p95_upper_ms,
        coverage: w.truncated ? "incomplete" : r.coverage_status,
        verdict: off
          ? "observed"
          : w.truncated && r.budget_status !== "breach"
            ? "incomplete"
            : r.budget_status,
      };
      const size = bytes(row);
      if (used + size > 112 * 1024) {
        omitted++;
        continue;
      }
      used += size;
      rows.push(row);
    }
  }
  return { rows, omitted };
}

function numeric(row: Observation, stat: string) {
  if (row.coverage !== "valid") return null;
  return stat === "count" ? row.sample_count : row.p95_upper_ms;
}

function key(row: Observation, clear: boolean) {
  return JSON.stringify([row.metric, clear ? { ...row.labels, build: "" } : row.labels]);
}

function byMetric(a: Observation, b: Observation) {
  return a.metric === b.metric ? order(a.labels, b.labels) : compare(a.metric, b.metric);
}

function series(rows: readonly Observation[], stat: string) {
  const groups = new Map<string, ReturnType<typeof observations>>();
  for (const row of [...rows].sort(byMetric).slice(0, 48)) {
    const id = key(row, false);
    const points = groups.get(id) ?? observations();
    points.push(row);
    groups.set(id, points);
  }
  return [...groups.values()].flatMap((group) => {
    const first = group[0];
    if (first === undefined) return [];
    return [
      {
        metric: first.metric,
        cohort: first.labels,
        unit: stat === "count" ? "{event}" : "ms",
        points: group.map((row) => ({
          from_ms: row.from_ms,
          to_ms: row.to_ms,
          value: numeric(row, stat),
          sample_count: row.sample_count,
          coverage: row.coverage,
        })),
      },
    ];
  });
}
function observations() {
  return new Array<Observation>();
}

function changes(
  q: T_Query,
  rows: readonly Observation[],
  old: readonly Observation[],
  complete: boolean,
) {
  const index = (row: Observation) => key(row, q.baseline_build !== undefined);
  const baseline = new Map(old.map((row) => [index(row), row]));
  const pairs = rows.map((current) => {
    const id = index(current);
    const before = baseline.get(id);
    baseline.delete(id);
    const a = numeric(current, q.stat);
    const b = before === undefined ? null : numeric(before, q.stat);
    const change = complete && a !== null && b !== null ? a - b : null;
    return {
      current,
      baseline: before ?? null,
      change,
      coverage: change === null ? "incomplete" : "valid",
    };
  });
  return [
    ...pairs,
    ...[...baseline.values()].sort(byMetric).map((row) => ({
      current: null,
      baseline: row,
      change: null,
      coverage: "incomplete",
    })),
  ];
}

function unavailable(reason: string) {
  return {
    kind: "unavailable",
    rows: [],
    coverage: {
      scan: "unavailable",
      population: "unavailable",
      clock: "unknown",
      issues: [reason],
      retained_from_ms: null,
      retained_to_ms: null,
    },
    omitted: 0,
    can_continue: false,
  };
}

export function latency(q: T_Query): unknown {
  if (q.stat === "sum") return unavailable("unsupported_frontend_stat");
  if (q.metrics.some((id) => !instruments.includes(id)))
    return unavailable("metric_not_in_population");
  const current = scan(q.current, q, false);
  if (current instanceof Refusal) return current;
  const { rows, omitted } = current;
  const complete = !q.current.truncated && omitted === 0;
  const issues = new Set<string>(q.current.issues);
  if (!q.pilot) issues.add("frontend_pilot_disabled");
  const status = (values: readonly { readonly coverage: string }[]) =>
    values.length === 0
      ? "unverified"
      : values.every((r) => r.coverage === "valid")
        ? "valid"
        : "incomplete";
  const coverage = {
    scan: q.current.truncated ? "partial" : "complete",
    clock: "observation",
    retained_from_ms: q.oldest_ms ?? null,
    retained_to_ms: q.newest_ms ?? null,
    issues: [...issues].sort(compare),
    population: q.current.truncated || issues.size !== 0 ? "incomplete" : status(rows),
  };
  const common = { coverage, omitted, can_continue: complete };
  switch (q.kind) {
    case "compare": {
      if (q.baseline === undefined) return unavailable("baseline_unavailable");
      const old = scan(q.baseline, q, true);
      if (old instanceof Refusal) return old;
      const ok = complete && !q.baseline.truncated && old.omitted === 0;
      const comparisons = changes(q, rows, old.rows, ok);
      for (const issue of q.baseline.issues) issues.add(issue);
      const combined = new Set([...issues].sort(compare));
      if (!ok) combined.add("comparison_incomplete");
      return {
        kind: "comparison",
        comparisons,
        coverage: {
          ...coverage,
          issues: [...combined],
          population: status(comparisons),
          scan: q.baseline.truncated ? "partial" : coverage.scan,
        },
        omitted: omitted + old.omitted,
        can_continue: ok,
      };
    }
    case "find":
      return {
        ...common,
        kind: "findings",
        rows: rows
          .filter((r) =>
            q.budget_status === undefined
              ? ["warn", "breach", "incomplete"].includes(r.verdict)
              : r.verdict === q.budget_status,
          )
          .map((r) => ({ ...r, type: "slo", at_ms: r.to_ms, evidence_ref: "at:" + (r.to_ms - 1) })),
      };
    case "top":
      return {
        ...common,
        kind: "ranks",
        rows: rows
          .sort((a, b) => {
            const delta = (numeric(b, q.stat) ?? -1) - (numeric(a, q.stat) ?? -1);
            return delta === 0 ? order(a.labels, b.labels) : delta;
          })
          .map((row, i) => {
            const value = numeric(row, q.stat);
            return { ...row, value, rank: complete && value !== null ? i + 1 : null };
          }),
      };
    case "series":
      return {
        kind: "series",
        series: series(rows, q.stat),
        coverage,
        omitted: omitted + Math.max(0, rows.length - 48),
        can_continue: false,
      };
  }
}
