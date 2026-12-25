import { uiResponseLabels } from "../web/src/uiResponseLabels.ts";
import { stallContextLabels } from "../web/src/stallContext.ts";
import { isAbsolute, join } from "node:path";
import { parseArgs } from "node:util";
import {
  type PerformanceOperation,
  type PerformanceOperationDefinition,
  performanceBounds,
  performanceOperations,
} from "../web/src/services/performanceMonitor.ts";
import { DeliveryCoverage, readDelivery, type Coverage } from "./frontend-performance-delivery.ts";
import { Command } from "./lib/command.ts";

const DEFAULT_OPERATION = "session.switch";
const LEGACY_BOUNDS = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10, 30, 60, 120];
const PAGE_SIZE = 128;
const MAX_PAGES = 64;
const MAX_ROWS = 512;
const MIN_DELIVERY_RATIO = 0.8;
const MIN_P95_SAMPLES = 20;
const DAY_MS = 86_400_000;
const LOCAL_ISSUES = new Set([
  "query_budget_exhausted",
  "requested_window_precedes_retained_evidence",
  "writer_health_inventory_truncated",
  "writer_history_compacted",
]);

/** `production.build_comparison` of the budget contract. The packaged report has
 * no contract file next to it; a contract test keeps the two equal. */
export const buildComparisonPolicy = {
  window_days: 7,
  over_ms: [200, 250, 500],
  min_samples: 20,
  min_baseline_samples: 100,
  min_baseline_builds: 3,
  min_over_samples: 5,
  min_share_increase: 0.03,
  min_share_ratio: 2,
  max_p_value: 0.0001,
  repeated_milestones: [
    "main_thread_stall/context",
    "main_thread_stall/end",
    "main_thread_stall/observed",
    "transcript.stream/end",
    "ui.response/end",
  ],
};
const MAX_HISTORY_BYTES = 4 * 1024 * 1024;
const MAX_COMPARISON_ROWS = 64;

type Fields = Record<string, string | number | boolean | null>;
type ObjectValue = Record<string, unknown>;

function object(value: unknown): ObjectValue {
  return value && typeof value === "object" ? (value as ObjectValue) : {};
}

function bucketCount(value: unknown): number {
  const n = typeof value === "string" && /^\d+$/.test(value) ? Number(value) : value;
  return typeof n === "number" && Number.isSafeInteger(n) && n >= 0 && n <= 1e9 ? n : NaN;
}

interface Group {
  labels: Record<string, string>;
  buckets: number[];
  bounds: number[];
  population: string;
  count: number;
}

interface Rollup {
  groups: Map<string, Group>;
  deliveries: Map<string, DeliveryCoverage>;
  issues: Set<string>;
  records: number;
}

function dimension(attrs: ObjectValue, key: string, allowed: readonly string[]): string | null {
  const value = attrs[key];
  return typeof value === "string" && allowed.includes(value) ? value : null;
}

function addRecord(state: Rollup, raw: unknown, instrument: string, milestones: string[]): void {
  const entry = object(raw);
  // Logs can use the same event name as an instrument.
  if (entry.signal === "logs" || entry.signal === "traces") return;
  const metric = object(entry.metric);
  const histogram = object(metric.histogram);
  const points = histogram.dataPoints;
  const point = Array.isArray(points) && points.length === 1 ? object(points[0]) : {};
  const attrs = object(entry.attributes);
  const delivery = readDelivery(attrs);
  const expectedBounds = delivery ? performanceBounds : LEGACY_BOUNDS;
  const bounds: unknown = point.explicitBounds;
  const buckets = Array.isArray(point.bucketCounts) ? point.bucketCounts.map(bucketCount) : [];
  const count = bucketCount(point.count);
  if (
    entry.signal !== "metrics" ||
    entry.event !== instrument ||
    metric.name !== instrument ||
    metric.unit !== "s" ||
    histogram.aggregationTemporality !== 1 ||
    !Array.isArray(bounds) ||
    bounds.length !== expectedBounds.length ||
    !bounds.every((bound, index) => bound === expectedBounds[index]) ||
    buckets.length !== expectedBounds.length + 1 ||
    buckets.reduce((sum, bucket) => sum + bucket, 0) !== count
  ) {
    state.issues.add("incompatible_histogram");
    return;
  }
  const platform = dimension(attrs, "platform", ["web", "macos", "ios", "other"]);
  const surface = dimension(attrs, "surface", ["desktop", "tablet", "mobile", "other"]);
  const milestone = dimension(attrs, "milestone", [...milestones, "coverage"]);
  const outcome = dimension(attrs, "outcome", [
    "completed",
    "failed",
    "superseded",
    "cancelled",
    "timeout",
  ]);
  if (!platform || !surface || !milestone || !outcome) {
    state.issues.add("incompatible_dimensions");
    return;
  }
  const build =
    typeof attrs.build === "string" && /^cowboy-v[0-9]{1,16}$/.test(attrs.build)
      ? attrs.build
      : "unknown";
  const engine = dimension(attrs, "engine", ["blink", "webkit", "gecko", "other"]) ?? "unknown";
  const source =
    dimension(attrs, "source", ["memory", "replica", "network", "unknown"]) ?? "unknown";
  const labels: Record<string, string> = {
    platform,
    surface,
    engine,
    build,
    source,
    milestone,
    outcome,
  };
  const context =
    instrument === performanceOperations["ui.response"].metric && milestone !== "coverage"
      ? uiResponseLabels
      : milestone === "context" || milestone === "observed"
        ? stallContextLabels
        : undefined;
  if (context) {
    for (const [key, allowed] of Object.entries(context)) {
      const label = dimension(attrs, key, allowed);
      if (label === null) {
        state.issues.add("incompatible_dimensions");
        return;
      }
      labels[key] = label;
    }
  }
  const population = populationOf(labels);
  const key = Object.values(labels).join("/");
  if (delivery) {
    let coverage = state.deliveries.get(population);
    if (!coverage) {
      coverage = new DeliveryCoverage();
      state.deliveries.set(population, coverage);
    }
    if (!coverage.add(delivery, key, buckets, milestone === "end")) return;
  }
  state.records++;
  if (milestone === "coverage") return;
  let group = state.groups.get(key);
  if (!group) {
    group = { labels, buckets: buckets.map(() => 0), bounds: expectedBounds, population, count: 0 };
    state.groups.set(key, group);
  }
  group.count += count;
  for (const [index, bucket] of buckets.entries()) {
    group.buckets[index] = (group.buckets[index] ?? 0) + bucket;
  }
}

function percentile(group: Group, rank: number): number | null {
  let remaining = Math.ceil(group.count * rank);
  for (const [index, count] of group.buckets.entries()) {
    remaining -= count;
    if (remaining <= 0) {
      const bound = group.bounds[index];
      return bound === undefined ? null : bound * 1000;
    }
  }
  return null;
}

export interface BuildSamples {
  build: string;
  buckets: number[];
  /** Seen in the reported window. Older builds are only a baseline. */
  current: boolean;
}

interface SlowShare {
  overMs: number;
  samples: number;
  previousSamples: number;
  pValue: number;
  regressed: boolean;
}

export interface BuildComparison {
  build: string;
  status: "regression" | "no_change_detected" | "insufficient_evidence";
  samples: number;
  previousBuilds: number;
  previousSamples: number;
  shares: SlowShare[];
}

const COMPARISON_ORDER = ["regression", "no_change_detected", "insufficient_evidence"] as const;

const sum = (counts: number[]) => counts.reduce((total, count) => total + count, 0);
const buildRank = (build: string | undefined): number => Number(build?.slice(8)) || 0;

/** Stirling's series, with exact sums for small values. */
function lnFactorial(n: number): number {
  if (n < 20) {
    let total = 0;
    for (let k = 2; k <= n; k++) total += Math.log(k);
    return total;
  }
  return n * Math.log(n) - n + 0.5 * Math.log(2 * Math.PI * n) + 1 / (12 * n) - 1 / (360 * n ** 3);
}

const lnChoose = (n: number, k: number) => lnFactorial(n) - lnFactorial(k) - lnFactorial(n - k);

/** One-sided Fisher exact test: the chance of at least `over` slow samples
 * among `count` if both sides shared one slow share. */
function fisherP(over: number, count: number, previousOver: number, previousCount: number): number {
  const slow = over + previousOver;
  let term = Math.exp(
    lnChoose(count, over) +
      lnChoose(previousCount, previousOver) -
      lnChoose(count + previousCount, slow),
  );
  let total = term;
  for (let x = over; x < Math.min(count, slow); x++) {
    term *= ((count - x) * (slow - x)) / ((x + 1) * (previousCount + x + 1 - slow));
    total += term;
    if (term < total * 1e-12) break;
  }
  return Math.min(total, 1);
}

function slowShare(overMs: number, buckets: number[], baseline: number[]): SlowShare {
  const policy = buildComparisonPolicy;
  const slower = (counts: number[]) =>
    sum(counts.filter((_, index) => !((performanceBounds[index] ?? Infinity) * 1000 <= overMs)));
  const [count, previousCount] = [sum(buckets), sum(baseline)];
  const [samples, previousSamples] = [slower(buckets), slower(baseline)];
  const share = samples / count;
  const previousShare = previousSamples / previousCount;
  const pValue = fisherP(samples, count, previousSamples, previousCount);
  const regressed =
    samples >= policy.min_over_samples &&
    share - previousShare >= policy.min_share_increase &&
    share >= policy.min_share_ratio * previousShare &&
    pValue <= policy.max_p_value;
  return { overMs, samples, previousSamples, pValue, regressed };
}

/** Judge one cohort's builds from the oldest to the newest. A build that
 * regressed never joins the baseline, so the builds after it stay flagged
 * until they recover or the window has moved past the earlier ones. */
export function compareBuilds(builds: BuildSamples[]): BuildComparison[] {
  const policy = buildComparisonPolicy;
  const baseline: number[] = Array.from({ length: performanceBounds.length + 1 }, () => 0);
  let previousBuilds = 0;
  const result: BuildComparison[] = [];
  for (const { build, buckets, current } of [...builds].sort(
    (a, b) => buildRank(a.build) - buildRank(b.build),
  )) {
    const samples = sum(buckets);
    const previousSamples = sum(baseline);
    const comparable =
      samples >= policy.min_samples &&
      previousSamples >= policy.min_baseline_samples &&
      previousBuilds >= policy.min_baseline_builds;
    const shares = comparable
      ? policy.over_ms.map((overMs) => slowShare(overMs, buckets, baseline))
      : [];
    const regressed = shares.some((share) => share.regressed);
    const status = regressed
      ? "regression"
      : comparable
        ? "no_change_detected"
        : "insufficient_evidence";
    if (current) result.push({ build, status, samples, previousBuilds, previousSamples, shares });
    if (regressed) continue;
    previousBuilds++;
    for (const [index, count] of buckets.entries())
      baseline[index] = (baseline[index] ?? 0) + count;
  }
  return result;
}

interface HistoryRow {
  code: string;
  labels: Record<string, string>;
  buckets: number[];
  day: string;
  observed: number | null;
  delivered: number | null;
}

export interface PerformanceHistory {
  rows: HistoryRow[];
  days: number;
  issues: Set<string>;
}

const HISTORY_LABELS = [
  "platform",
  "surface",
  "engine",
  "build",
  "source",
  "milestone",
  "outcome",
  "kind",
  "trigger",
];

/** One archived `*.histogram` row. Milestones this version does not know stay
 * readable; rows of another schema or other bounds are refused. */
function historyRow(line: string, day: string): HistoryRow | "other" | "incomplete" | null {
  let entry: ObjectValue;
  try {
    entry = object(JSON.parse(line) as unknown);
  } catch {
    return null;
  }
  const { code } = entry;
  const fields = object(entry.fields);
  if (typeof code !== "string") return null;
  if (code.endsWith(".coverage") && fields.local_query_complete !== true) return "incomplete";
  if (!code.endsWith(".histogram")) return "other";
  const labels: Record<string, string> = {};
  for (const key of HISTORY_LABELS) {
    const value = fields[key];
    if (value === undefined && (key === "kind" || key === "trigger")) continue;
    if (typeof value !== "string" || !/^[a-z0-9_.-]{1,64}$/.test(value)) return null;
    labels[key] = value;
  }
  // Legacy histograms have other bounds and no engine.
  if (labels.engine === "unknown") return "other";
  const buckets = String(fields.bucket_counts).split(",").map(bucketCount);
  if (
    fields.bucket_upper_bounds_ms !== performanceBounds.map((value) => value * 1000).join(",") ||
    buckets.length !== performanceBounds.length + 1 ||
    !buckets.every(Number.isSafeInteger)
  )
    return null;
  const counter = (value: unknown) => (typeof value === "number" ? value : null);
  return {
    code,
    labels,
    buckets,
    day,
    observed: counter(fields.observed_begun),
    delivered: counter(fields.delivered_ends),
  };
}

/** The closed daily reports before `from`, as far as the comparison looks back. */
export async function readHistory(
  directory: string | undefined,
  from: number,
): Promise<PerformanceHistory> {
  const history: PerformanceHistory = { rows: [], days: 0, issues: new Set() };
  if (!directory) {
    history.issues.add("history_not_configured");
    return history;
  }
  const lastDay = Math.floor(from / DAY_MS) * DAY_MS;
  for (let back = 1; back < buildComparisonPolicy.window_days; back++) {
    const day = new Date(lastDay - back * DAY_MS).toISOString().slice(0, 10);
    const file = Bun.file(join(directory, `${day}.jsonl`));
    const text =
      file.size > 0 && file.size <= MAX_HISTORY_BYTES ? await file.text().catch(() => "") : "";
    if (!text) {
      history.issues.add("history_day_unavailable");
      continue;
    }
    history.days++;
    for (const line of text.split("\n")) {
      if (!line) continue;
      const row = historyRow(line, day);
      if (row === null) history.issues.add("history_row_incompatible");
      else if (row === "incomplete") history.issues.add("history_day_incomplete");
      else if (row !== "other") history.rows.push(row);
    }
  }
  return history;
}

interface Cohort {
  labels: Record<string, string>;
  builds: Map<string, BuildSamples>;
}

/** Merge the reported window with the archive into cohorts of every closed
 * label except the build. */
function comparisonCohorts(
  operation: PerformanceOperation,
  groups: { labels: Record<string, string>; buckets: number[]; current: boolean }[],
): Cohort[] {
  const cohorts = new Map<string, Cohort>();
  for (const { labels: all, buckets, current } of groups) {
    const { build = "unknown", ...labels } = all;
    if (
      !buildRank(build) ||
      buildComparisonPolicy.repeated_milestones.includes(`${operation}/${labels.milestone}`)
    )
      continue;
    const key = HISTORY_LABELS.map((label) => labels[label] ?? "").join("/");
    const cohort = cohorts.get(key) ?? { labels, builds: new Map<string, BuildSamples>() };
    cohorts.set(key, cohort);
    const samples = cohort.builds.get(build);
    cohort.builds.set(build, {
      build,
      buckets: buckets.map((count, index) => count + (samples?.buckets[index] ?? 0)),
      current: current || samples?.current === true,
    });
  }
  return [...cohorts.values()];
}

const populationOf = (labels: Record<string, string>) =>
  [labels.platform, labels.surface, labels.engine, labels.build].join("/");

/** Delivered share of each population over the window. Every row of a
 * population repeats the counters of its day, so a day counts once. */
function deliveryRatios(
  coverage: Map<string, Coverage | undefined>,
  history: HistoryRow[],
): Map<string, number> {
  const totals = new Map<string, { observed: number; delivered: number }>();
  const add = (population: string, observed: number, delivered: number) => {
    const total = totals.get(population) ?? { observed: 0, delivered: 0 };
    totals.set(population, {
      observed: total.observed + observed,
      delivered: total.delivered + delivered,
    });
  };
  for (const [population, counts] of coverage)
    if (counts) add(population, counts.observed, counts.delivered);
  const seen = new Set<string>();
  for (const { labels, day, observed, delivered } of history) {
    const population = populationOf(labels);
    const key = `${day}/${population}`;
    if (observed === null || delivered === null || seen.has(key)) continue;
    seen.add(key);
    add(population, observed, delivered);
  }
  return new Map(
    [...totals]
      .filter(([, total]) => total.observed > 0)
      .map(([population, total]) => [population, total.delivered / total.observed]),
  );
}

function comparisonFields(
  operation: PerformanceOperation,
  groups: Iterable<Group>,
  coverage: Map<string, Coverage | undefined>,
  history: PerformanceHistory,
  complete: boolean,
): { summary: Fields; rows: Fields[] } {
  const code = `${operation.replaceAll(".", "_")}.histogram`;
  const archived = history.rows.filter((row) => row.code === code);
  const cohorts = comparisonCohorts(operation, [
    ...[...groups]
      .filter((group) => group.bounds === performanceBounds)
      .map(({ labels, buckets }) => ({ labels, buckets, current: true })),
    ...archived.map(({ labels, buckets }) => ({ labels, buckets, current: false })),
  ]);
  const ratios = deliveryRatios(coverage, archived);
  const found = cohorts
    .flatMap(({ labels, builds }) =>
      compareBuilds([...builds.values()]).map((comparison) => ({ labels, comparison })),
    )
    .sort(
      (a, b) =>
        COMPARISON_ORDER.indexOf(a.comparison.status) -
          COMPARISON_ORDER.indexOf(b.comparison.status) ||
        buildRank(b.comparison.build) - buildRank(a.comparison.build),
    );
  const evidenceComplete = complete && history.issues.size === 0;
  const count = (status: BuildComparison["status"]) =>
    found.filter(({ comparison }) => comparison.status === status).length;
  const rows = found.slice(0, MAX_COMPARISON_ROWS).map(({ labels, comparison }): Fields => {
    const { build, status, samples, previousBuilds, previousSamples, shares } = comparison;
    const ratio = ratios.get(populationOf({ ...labels, build })) ?? null;
    const regressed = shares.filter((share) => share.regressed);
    return {
      ...labels,
      build,
      status,
      // Low delivery does not hide a regression; it marks its evidence.
      evidence:
        evidenceComplete && ratio !== null && ratio >= MIN_DELIVERY_RATIO
          ? "complete"
          : "incomplete",
      client_coverage: ratio,
      samples,
      previous_builds: previousBuilds,
      previous_samples: previousSamples,
      over_ms: shares.map((share) => share.overMs).join(",") || null,
      samples_over: shares.map((share) => share.samples).join(",") || null,
      previous_samples_over: shares.map((share) => share.previousSamples).join(",") || null,
      p_values: shares.map((share) => share.pValue.toExponential(1)).join(",") || null,
      regressed_over_ms: regressed.map((share) => share.overMs).join(",") || null,
    };
  });
  return {
    summary: {
      regressions: count("regression"),
      no_change_detected: count("no_change_detected"),
      insufficient_evidence: count("insufficient_evidence"),
      omitted_comparisons: found.length - rows.length,
      history_days: history.days,
      history_issues: [...history.issues].sort().join(",") || null,
    },
    rows,
  };
}

type QueryPage = (after?: string) => Promise<unknown>;

export async function performanceReport(
  read: QueryPage,
  from: number,
  to: number,
  operation: PerformanceOperation = DEFAULT_OPERATION,
  history?: PerformanceHistory,
) {
  const definition: PerformanceOperationDefinition = performanceOperations[operation];
  const milestones = [
    "end",
    ...Object.values(definition.milestones),
    ...Object.values(definition.intervalsToEnd ?? {}),
  ];
  const prefix = operation.replaceAll(".", "_");
  const state: Rollup = { groups: new Map(), deliveries: new Map(), issues: new Set(), records: 0 };
  const cursors = new Set<string>();
  let after: string | undefined;
  for (let pageNumber = 0; pageNumber < MAX_PAGES; pageNumber++) {
    const report = object(await read(after).catch(() => null));
    const results = Array.isArray(report.results) ? report.results : [];
    const page = object(object(results[0]).result);
    const coverage = object(page.coverage);
    if (
      report.schema !== "cowboy.logs.report/v1" ||
      report.sources_complete !== true ||
      results.length !== 1 ||
      page.schema !== "cowboy.logs.page/v1" ||
      !Array.isArray(page.items) ||
      page.items.length > PAGE_SIZE ||
      !Array.isArray(coverage.issues) ||
      typeof coverage.truncated !== "boolean"
    ) {
      state.issues.add("source_unavailable");
      break;
    }
    for (const issue of coverage.issues) {
      state.issues.add(
        typeof issue === "string" && LOCAL_ISSUES.has(issue) ? issue : "local_evidence_incomplete",
      );
    }
    for (const item of page.items) addRecord(state, item, definition.metric, milestones);
    if (state.issues.has("query_budget_exhausted")) break;

    const cursor = page.next_cursor;
    if (cursor === null && !coverage.truncated) break;
    if (
      !coverage.truncated ||
      typeof cursor !== "string" ||
      !cursor ||
      cursor.length > 2048 ||
      cursors.has(cursor)
    ) {
      state.issues.add("incomplete_pagination");
      break;
    }
    cursors.add(cursor);
    after = cursor;
    if (pageNumber === MAX_PAGES - 1) state.issues.add("page_budget_exhausted");
  }

  const coverageByPopulation = new Map(
    [...state.deliveries].map(([population, coverage]) => [population, coverage.summarize()]),
  );
  if ([...coverageByPopulation.values()].includes(undefined))
    state.issues.add("inconsistent_delivery");
  const groups = [...state.groups.values()].sort(compareGroups);
  const newestBuilds = new Set(groups.map((group) => group.labels.build));
  const keepBuilds = new Set([...newestBuilds].slice(0, 8));
  const visibleGroups = groups.filter((group) => keepBuilds.has(group.labels.build));
  if (visibleGroups.length > MAX_ROWS) state.issues.add("group_budget_exhausted");
  const complete = state.issues.size === 0;
  const base = {
    schema_version: 2,
    from_ms: from,
    to_ms: to,
    local_query_complete: complete,
    unobserved_page_tail: "unknown",
  };
  const row = (code: string, msg: string, fields: Fields, level = "info") => ({
    ts_ms: to,
    level,
    service: "cowboy-frontend-performance",
    code: `${prefix}.${code}`,
    msg,
    fields: { ...base, ...fields } as Fields,
  });
  // Without an archive argument the caller asked for the distributions alone.
  const comparison =
    history &&
    comparisonFields(operation, state.groups.values(), coverageByPopulation, history, complete);
  return [
    row("coverage", `${definition.label} evidence coverage`, {
      ...coverageFields(mergeCoverage(coverageByPopulation.values())),
      histogram_records: state.records,
      omitted_groups: groups.length - Math.min(visibleGroups.length, MAX_ROWS),
      issues: [...state.issues].sort().join(",") || null,
    }),
    ...visibleGroups.slice(0, MAX_ROWS).map((group) => {
      const coverage = coverageFields(coverageByPopulation.get(group.population));
      const reliable =
        complete &&
        group.count >= MIN_P95_SAMPLES &&
        typeof coverage.client_coverage === "number" &&
        coverage.client_coverage >= MIN_DELIVERY_RATIO;
      return row("histogram", `${definition.label} duration distribution`, {
        ...group.labels,
        ...coverage,
        samples: group.count,
        p50_upper_bound_ms: reliable ? percentile(group, 0.5) : null,
        p95_upper_bound_ms: reliable ? percentile(group, 0.95) : null,
        bucket_counts: group.buckets.join(","),
        bucket_upper_bounds_ms: group.bounds.map((value) => value * 1000).join(","),
      });
    }),
    ...(comparison
      ? [
          row(
            "build_comparison_summary",
            `${definition.label} builds against earlier builds`,
            comparison.summary,
          ),
          ...comparison.rows.map((fields) =>
            row(
              "build_comparison",
              `${definition.label} build against earlier builds`,
              fields,
              fields.status === "regression" ? "warn" : "info",
            ),
          ),
        ]
      : []),
  ];
}

function compareGroups(a: Group, b: Group): number {
  return (
    buildRank(b.labels.build) - buildRank(a.labels.build) ||
    Object.values(a.labels).join("/").localeCompare(Object.values(b.labels).join("/"))
  );
}

function mergeCoverage(values: Iterable<Coverage | undefined>): Coverage | undefined {
  let combined: Coverage | undefined;
  for (const coverage of values) {
    if (!coverage) continue;
    combined ??= {
      observed: 0,
      delivered: 0,
      droppedActive: 0,
      droppedBuffer: 0,
      missing: 0,
      pending: 0,
      gaps: 0,
    };
    for (const key of Object.keys(combined) as (keyof Coverage)[]) combined[key] += coverage[key];
  }
  return combined;
}

function coverageFields(coverage: Coverage | undefined): Fields {
  return {
    client_coverage: coverage?.observed ? coverage.delivered / coverage.observed : "unknown",
    observed_begun: coverage?.observed ?? null,
    delivered_ends: coverage?.delivered ?? null,
    dropped_active: coverage?.droppedActive ?? null,
    dropped_buffer: coverage?.droppedBuffer ?? null,
    missing_samples: coverage?.missing ?? null,
    pending_after: coverage?.pending ?? null,
    sequence_gaps: coverage?.gaps ?? null,
  };
}

async function main(): Promise<void> {
  const { values } = parseArgs({
    options: {
      directory: { type: "string" },
      cowboy: { type: "string", default: "cowboy" },
      history: { type: "string" },
      operation: { type: "string", default: DEFAULT_OPERATION },
      all: { type: "boolean", default: false },
      "from-ms": { type: "string" },
      "to-ms": { type: "string" },
    },
  });
  const { directory, cowboy } = values;
  if (!directory || !isAbsolute(directory)) {
    throw new Error("Pass --directory with the absolute Cowboy local logs path");
  }
  // systemd passes the daily unit its StateDirectory, which is the archive.
  const archive = values.history ?? process.env.STATE_DIRECTORY?.split(":")[0];
  if (archive && !isAbsolute(archive)) {
    throw new Error("Pass --history with the absolute path of the daily report archive");
  }
  if (!Object.hasOwn(performanceOperations, values.operation)) {
    throw new Error(
      `Pass --operation with one of ${Object.keys(performanceOperations).join(", ")}`,
    );
  }
  const operations = values.all
    ? (Object.keys(performanceOperations) as PerformanceOperation[])
    : [values.operation as PerformanceOperation];
  const now = Date.now();
  const today = Math.floor(now / DAY_MS) * DAY_MS;
  const to = values["to-ms"] === undefined ? today : Number(values["to-ms"]);
  const from = values["from-ms"] === undefined ? to - DAY_MS : Number(values["from-ms"]);
  if (
    !Number.isSafeInteger(from) ||
    !Number.isSafeInteger(to) ||
    from < 0 ||
    to <= from ||
    to > now ||
    to - from > DAY_MS
  ) {
    throw new Error("Pass a closed Unix-millisecond window of at most one day");
  }
  const history = await readHistory(archive, from);
  for (const operation of operations) {
    const timeout = AbortSignal.timeout(20_000);
    const rows = await performanceReport(
      async (after) => {
        if (timeout.aborted) return null;
        const result = await new Command(cowboy, {
          args: [
            "logs",
            "--directory",
            directory,
            "query",
            "--event",
            performanceOperations[operation].metric,
            "--service",
            "cowboy-web",
            "--from",
            String(from),
            "--to",
            String(to),
            "--limit",
            String(PAGE_SIZE),
            ...(after ? ["--after", after] : []),
          ],
          signal: timeout,
          stderr: "null",
        }).output();
        if (!result.success) return null;
        return JSON.parse(new TextDecoder().decode(result.stdout)) as unknown;
      },
      from,
      to,
      operation,
      history,
    );
    for (const row of rows) console.log(JSON.stringify(row));
  }
}

if (import.meta.main) await main();
