import budgets from "./budgets";
import {
  type T_Dimensions,
  type T_Filters,
  type T_Window,
  type T_Overview,
  Refusal,
  decodeIncidentValue,
  decodeUiValue,
} from "./contract.generated";
import {
  add,
  budget,
  count,
  Delivery,
  newest,
  over,
  percentile,
  verdict,
  type Histogram,
} from "./histogram";
import { incidents, rollups } from "./ui";
import { bytes, compare } from "./common";
import { comparisons, dayMs, start } from "./comparison";

export function matches(items: readonly string[], s: string): boolean {
  return items.length === 0 || items.includes(s);
}

function population(l: T_Dimensions) {
  return JSON.stringify([l.operation, l.platform, l.surface, l.engine, l.build]);
}

function cohort(l: T_Dimensions) {
  return JSON.stringify([l.operation, l.surface, l.engine]);
}

function groupOf(labels: T_Dimensions) {
  const histogram: Histogram = [];
  const compared: Histogram = [];
  return { labels, histogram, compared, current: false, trend: new Map<number, Histogram>() };
}

function collect(window: T_Window, step: number) {
  const groups = new Map<string, ReturnType<typeof groupOf>>();
  const deliveries = new Map<string, Delivery>();
  const incomplete = new Set<string>();
  const problems = new Map<string, ReturnType<typeof buildSet>>();
  const issue = (l: T_Dimensions, reason: string) => {
    const issues = problems.get(cohort(l)) ?? new Set<string>();
    issues.add(reason);
    problems.set(cohort(l), issues);
  };
  const from = start(window.from_ms, window.to_ms);
  for (const p of window.points) {
    const l = p.labels;
    if (p.at < window.from_ms || p.at > window.to_ms) continue;
    if (p.buckets.length !== 22 && p.buckets.length !== 15) return new Refusal();
    if (p.delivery !== undefined) {
      const delivery = deliveries.get(population(l)) ?? new Delivery();
      deliveries.set(population(l), delivery);
      if (!delivery.accept(p, p.delivery)) continue;
    }
    if (l.milestone === "coverage") continue;
    const key = JSON.stringify(l);
    const group = groups.get(key) ?? groupOf(l);
    if (group.histogram.length !== 0 && p.buckets.length !== group.histogram.length) {
      issue(l, "incompatible_histogram");
      continue;
    }
    group.histogram = add(group.histogram, p.buckets);
    if (step > 0) {
      const i = Math.floor((Math.min(p.at, window.to_ms - 1) - window.from_ms) / step);
      group.trend.set(i, add(group.trend.get(i) ?? [], p.buckets));
    }
    if (p.at >= from) {
      group.compared = add(group.compared, p.buckets);
      group.current ||= p.at >= window.to_ms - dayMs;
    }
    groups.set(key, group);
  }
  const totals = new Map([...deliveries].map(([key, d]) => [key, d.summarize()]));
  for (const { labels: l } of window.points) {
    const key = population(l);
    if (!totals.has(key)) continue;
    const t = totals.get(key);
    if (t === undefined) issue(l, "inconsistent_delivery");
    if (
      t === undefined ||
      t.observed_begun === 0 ||
      t.delivered_ends / t.observed_begun < budgets.min_delivery_ratio
    )
      incomplete.add(cohort(l));
  }
  return { groups, totals, incomplete, problems, from };
}

function evaluate(
  group: ReturnType<typeof groupOf>,
  data: Exclude<ReturnType<typeof collect>, Refusal>,
  window: T_Window,
) {
  const { labels: l, histogram: h } = group;
  const d = data.totals.get(population(l));
  const issues = [
    ...window.issues,
    ...(window.operation_issues[l.operation] ?? []),
    ...(data.problems.get(cohort(l)) ?? []),
  ];
  const complete = issues.length === 0 && !window.truncated;
  const ratio =
    d === undefined || d.observed_begun === 0 ? null : d.delivered_ends / d.observed_begun;
  const valid = complete && ratio !== null && ratio >= budgets.min_delivery_ratio;
  const reliable = valid && count(h) >= budgets.min_samples;
  const unseen =
    !window.truncated &&
    d !== undefined &&
    issues.every((i) => i === "requested_window_precedes_retained_evidence")
      ? d.observed_begun - d.delivered_ends
      : null;
  const b = budget(l);
  const status = verdict(b, h, valid, d !== undefined, unseen);
  const p = (rank: number) => (reliable ? percentile(h, rank) : null);
  const row = {
    labels: l,
    sample_count: count(h),
    delivery_ratio: ratio,
    ...(d === undefined ? {} : { delivery: d }),
    coverage_status: valid ? ("valid" as const) : ("incomplete" as const),
    budget_status: status,
    ...(status === "breach" && !valid ? { certain_breach: true } : {}),
    ...(b === undefined
      ? {}
      : {
          budget_id: b.id,
          budget_target_ms: b.pass_p95_ms,
          ...(b.breach_p95_ms === null ? {} : { budget_breach_ms: b.breach_p95_ms }),
          ...(b.recurring_over_ms === undefined
            ? {}
            : { over_budget_samples: over(h, b.recurring_over_ms) }),
        }),
    p50_upper_ms: p(50),
    p95_upper_ms: p(95),
    p99_upper_ms: p(99),
    ...(reliable && p(95) === null ? { p95_overflow: true } : {}),
  };
  return { ...group, delivery_ratio: ratio, complete, row };
}

function buildSet() {
  return new Set<string>();
}
const priority = {
  breach: 0,
  warn: 1,
  pass: 2,
  incomplete: 3,
  insufficient_samples: 3,
  observed: 4,
};
function aggregate(window: T_Window, step: number, preCap: (l: T_Dimensions) => boolean) {
  const data = collect(window, step);
  if (data instanceof Refusal) return data;
  const summaries = [...data.groups.values()].map((g) => evaluate(g, data, window));
  const retained = new Map<
    string,
    { readonly builds: ReturnType<typeof buildSet>; readonly size: number }
  >();
  const rows = summaries
    .filter((s) => preCap(s.labels))
    .sort((a, b) => newest(a.labels, b.labels))
    .filter(({ labels: l }) => {
      const op = retained.get(l.operation) ?? { builds: new Set<string>(), size: 0 };
      if (op.size >= 512 || (op.builds.size >= 8 && !op.builds.has(l.build))) return false;
      op.builds.add(l.build);
      retained.set(l.operation, { builds: op.builds, size: op.size + 1 });
      return true;
    })
    .sort((a, b) => {
      const diff = priority[a.row.budget_status] - priority[b.row.budget_status];
      return diff === 0 ? newest(a.labels, b.labels) : diff;
    });
  return { ...data, summaries, rows };
}
export function interval(
  w: T_Window,
): { readonly rows: readonly IntervalRow[]; readonly omitted: number } | Refusal {
  const data = aggregate(w, 0, () => true);
  if (data instanceof Refusal) return data;
  return { rows: data.rows.map((s) => s.row), omitted: data.summaries.length - data.rows.length };
}
interface IntervalRow {
  readonly labels: T_Dimensions;
  readonly sample_count: number;
  readonly p95_upper_ms: number | null;
  readonly delivery_ratio: number | null;
  readonly coverage_status: "valid" | "incomplete";
  readonly budget_status: import("./contract.generated").T_Verdict;
}

function inPopulation(f: T_Filters, l: T_Dimensions) {
  return matches(f.surface, l.surface) && matches(f.engine, l.engine);
}

export function overview(facts: T_Overview): unknown {
  const { window: w, filters: f, bucket_ms: step } = facts;
  const n = Math.ceil((w.to_ms - w.from_ms) / step);
  if (step === 0 || n < 1 || n > 512) return new Refusal();
  const pre = (l: T_Dimensions) =>
    inPopulation(f, l) && matches(f.build, l.build) && matches(f.operation, l.operation);
  const selected = (l: T_Dimensions) => pre(l) && matches(f.milestone, l.milestone);
  const data = aggregate(w, facts.include_trends ? step : 0, pre);
  if (data instanceof Refusal) return data;
  const issues = new Set<string>([...w.issues, ...Object.values(w.operation_issues).flat()]);
  let incomplete = false;
  for (const { labels: l } of w.points) {
    if (!inPopulation(f, l)) continue;
    incomplete ||= data.incomplete.has(cohort(l));
    for (const issue of data.problems.get(cohort(l)) ?? []) issues.add(issue);
  }
  const complete = issues.size === 0 && !w.truncated;
  const counts = {
    pass: 0,
    warn: 0,
    breach: 0,
    insufficient_samples: 0,
    incomplete: 0,
    observed: 0,
  };
  const summaries = data.summaries.filter((g) => inPopulation(f, g.labels));
  for (const { row } of summaries) {
    counts[row.budget_status]++;
    incomplete ||= row.coverage_status !== "valid";
  }
  const show = (s: (typeof summaries)[number]) =>
    selected(s.labels) && matches(f.budget_status, s.row.budget_status);
  const matched = summaries.filter(show).length;
  const rows = data.rows
    .filter(show)
    .slice(0, 24)
    .map(({ row, trend }) => {
      if (!facts.include_trends) return row;
      return {
        ...row,
        trend: Array.from({ length: n }, (_, i) => {
          const h = trend.get(i) ?? [];
          return {
            start_ms: w.from_ms + i * step,
            count: count(h),
            p95_upper_ms:
              row.coverage_status === "valid" && count(h) >= budgets.min_samples
                ? percentile(h, 95)
                : null,
          };
        }),
      };
    });
  const builds = comparisons(data.summaries, data.from, selected);
  const sections = facts.sections;
  const ui = decodeUiValue(rollups({ tag: "ui", rows: sections?.anomalies ?? [] }));
  const journal = decodeIncidentValue(
    incidents({
      tag: "incidents",
      rows: sections?.incidents ?? [],
      from_ms: w.from_ms,
      to_ms: w.to_ms,
      floor_inside_window: sections?.floor_inside_window ?? false,
    }),
  );
  if (ui instanceof Refusal || journal instanceof Refusal) return new Refusal();
  const base = {
    ...ui,
    ...journal,
    ...(sections === undefined ? {} : { ui_anomalies: sections.ui_anomalies }),
    anomaly_rollups: [...ui.anomaly_rollups],
    runtime_incidents: [...journal.runtime_incidents],
    ...builds,
    build_regressions: [...builds.build_regressions],
    issues: [...issues].sort(compare),
    local_query_complete: complete,
    coverage_status:
      incomplete || (summaries.length > 0 && !complete)
        ? "incomplete"
        : summaries.length > 0
          ? "valid"
          : "no_data",
    status_counts: counts,
    matched_slo_rows: matched,
    truncated: w.truncated,
    slo_rows: rows,
    unobserved_page_tail: "unknown",
  };
  let exhausted = matched > rows.length;
  const cap = (facts.include_trends ? 24 : 10) * 1024 - (sections?.reserved_bytes ?? 0);
  const costs = () => [
    { items: rows, trim: () => rows.pop() },
    {
      items: base.build_regressions,
      trim: () => {
        base.build_regressions.pop();
        base.omitted_build_regressions++;
      },
    },
    {
      items: base.anomaly_rollups,
      trim: () => {
        base.anomaly_rollups.pop();
        base.omitted_anomaly_rollups++;
      },
    },
    {
      items: base.runtime_incidents,
      trim: () => {
        base.runtime_incidents.pop();
        base.omitted_runtime_incidents++;
        base.runtime_incidents_truncated = true;
      },
    },
  ];
  for (;;) {
    const value = {
      ...base,
      omitted_slo_rows: matched - rows.length,
      response_budget_exhausted: exhausted,
      ...(exhausted
        ? {
            next_hint:
              "narrow operation/build/milestone/budget_status or from_ms/to_ms; omit trends for a smaller response",
          }
        : {}),
    };
    if (bytes(value) <= cap) return value;
    // max_by_key chooses the last maximum on a tie.
    const largest = costs()
      .filter((x) => x.items.length > 0)
      .reverse()
      .map((x) => ({ size: bytes(x.items), trim: x.trim }))
      .sort((a, b) => b.size - a.size)[0];
    if (largest === undefined) return new Refusal();
    largest.trim();
    exhausted = true;
  }
}
