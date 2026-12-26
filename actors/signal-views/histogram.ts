import type { T_Batch, T_Dimensions, T_Point, T_Verdict } from "./contract.generated";
import budgets from "./budgets";
import { compare } from "./common";

const modern = [
  5, 10, 16, 33, 50, 75, 100, 150, 200, 250, 300, 400, 500, 750, 1000, 2500, 5000, 10000, 30000,
  60000, 120000,
];
const legacy = [5, 10, 25, 50, 100, 250, 500, 1000, 2500, 5000, 10000, 30000, 60000, 120000];
export type Histogram = readonly number[];
export function count(h: Histogram): number {
  return h.reduce((a, b) => a + b, 0);
}
export function add(a: Histogram, b: Histogram): Histogram {
  return b.map((n, i) => n + (a[i] ?? 0));
}
export function percentile(h: Histogram, rank: number): number | null {
  let rest = Math.ceil((count(h) * rank) / 100);
  if (rest === 0) return null;
  for (const [index, n] of h.entries()) {
    rest -= n;
    if (rest <= 0) return (h.length === 22 ? modern : legacy)[index] ?? null;
  }
  return null;
}
export function over(h: Histogram, edge: number): number {
  const bounds = h.length === 22 ? modern : legacy;
  return h.reduce((n, v, i) => n + ((bounds[i] ?? Number.MAX_VALUE) > edge ? v : 0), 0);
}
export function buildRank(build: string): bigint {
  return /^cowboy-v[0-9]{1,16}$/.test(build) ? BigInt(build.slice(8)) : 0n;
}
export function order(a: T_Dimensions, b: T_Dimensions): number {
  for (const key of [
    "operation",
    "milestone",
    "platform",
    "surface",
    "engine",
    "build",
    "source",
    "outcome",
  ] as const) {
    if (a[key] !== b[key]) return compare(a[key], b[key]);
  }
  return compare(
    JSON.stringify(
      Object.entries(a)
        .slice(8)
        .sort(([x], [y]) => compare(x, y)),
    ),
    JSON.stringify(
      Object.entries(b)
        .slice(8)
        .sort(([x], [y]) => compare(x, y)),
    ),
  );
}
export function newest(a: T_Dimensions, b: T_Dimensions): number {
  const rank = Number(buildRank(b.build) - buildRank(a.build));
  return rank === 0 ? order(a, b) : rank;
}

interface Budget {
  readonly id: string;
  readonly operation: string;
  readonly milestone: string;
  readonly source: string;
  readonly kinds?: readonly string[];
  readonly pass_p95_ms: number;
  readonly warn_p95_ms: number | null;
  readonly breach_p95_ms: number | null;
  readonly recurring_over_ms?: number;
  readonly recurring_count?: number;
}

export function budget(labels: T_Dimensions): Budget | undefined {
  if (
    labels.outcome !== "completed" ||
    !(
      labels.platform === "web" ||
      labels.platform === "macos" ||
      (labels.platform === "ios" && labels.surface !== "desktop")
    )
  )
    return undefined;
  const cohort = [budgets, ...budgets.webkit_cohorts].find(
    (c) => c.population.surface === labels.surface && c.population.engine === labels.engine,
  );
  return cohort?.duration_slos.find(
    (b: Budget) =>
      b.operation === labels.operation &&
      b.milestone === labels.milestone &&
      b.source === labels.source &&
      (b.kinds === undefined || b.kinds.length === 0 || b.kinds.includes(labels.kind ?? "")),
  );
}

export function verdict(
  b: Budget | undefined,
  h: Histogram,
  valid: boolean,
  consistent: boolean,
  unseen: number | null,
): T_Verdict {
  if (b === undefined) return "observed";
  const slow = b.recurring_over_ms === undefined ? 0 : over(h, b.recurring_over_ms);
  if (consistent && b.recurring_count !== undefined && slow >= b.recurring_count) return "breach";
  const n = count(h);
  if (!valid) {
    if (
      consistent &&
      unseen !== null &&
      b.breach_p95_ms !== null &&
      n >= budgets.min_samples &&
      n + unseen - over(h, b.breach_p95_ms) < Math.ceil(((n + unseen) * 95) / 100)
    )
      return "breach";
    return "incomplete";
  }
  if (n < budgets.min_samples) return "insufficient_samples";
  const p = percentile(h, 95) ?? Number.MAX_VALUE;
  if (b.breach_p95_ms !== null && p > b.breach_p95_ms) return "breach";
  if (p > b.pass_p95_ms || (b.warn_p95_ms !== null && p > b.warn_p95_ms) || slow > 0) return "warn";
  return "pass";
}

function batchOf(snapshot: T_Batch) {
  return { snapshot, received: 0, points: new Map<string, string>() };
}
type Batch = ReturnType<typeof batchOf>;
function batches() {
  return new Map<number, Batch>();
}
export class Delivery {
  private readonly pages = new Map<number, ReturnType<typeof batches>>();
  private invalid = false;

  accept(point: T_Point, snapshot: T_Batch): boolean {
    const page = this.pages.get(snapshot.page) ?? new Map<number, Batch>();
    this.pages.set(snapshot.page, page);
    const batch = page.get(snapshot.sequence) ?? batchOf(snapshot);
    page.set(snapshot.sequence, batch);
    const key = JSON.stringify(point.labels);
    const value = JSON.stringify(point.buckets);
    const prior = batch.points.get(key);
    if (
      JSON.stringify(snapshot) !== JSON.stringify(batch.snapshot) ||
      (prior !== undefined && prior !== value)
    ) {
      this.invalid = true;
      return false;
    }
    if (prior !== undefined) return false;
    batch.points.set(key, value);
    if (point.labels.milestone === "end") batch.received += count(point.buckets);
    return true;
  }

  summarize(): DeliveryTotals | undefined {
    if (this.invalid || this.pages.size === 0) return undefined;
    const total = {
      observed_begun: 0,
      delivered_ends: 0,
      dropped_active: 0,
      dropped_buffer: 0,
      missing_samples: 0,
      pending_after: 0,
      sequence_gaps: 0,
    };
    for (const page of this.pages.values()) {
      const sorted = [...page.values()].sort((a, b) => a.snapshot.sequence - b.snapshot.sequence);
      const first = sorted[0]?.snapshot;
      const last = sorted.at(-1)?.snapshot;
      if (first === undefined || last === undefined) return undefined;
      const begun = last.begun + first.pending_before - first.begun_before;
      const delivered = sorted.reduce((sum, b) => sum + b.received, 0);
      const active = last.dropped_active - first.dropped_active_before;
      const buffer = last.dropped_buffer - first.dropped_buffer_before;
      const missing = begun - delivered - active - buffer - last.pending;
      if (Math.min(active, buffer, missing) < 0) return undefined;
      total.observed_begun += begun;
      total.delivered_ends += delivered;
      total.dropped_active += active;
      total.dropped_buffer += buffer;
      total.missing_samples += missing;
      total.pending_after += last.pending;
      total.sequence_gaps += last.sequence - first.sequence + 1 - page.size;
    }
    return total;
  }
}
export interface DeliveryTotals {
  readonly observed_begun: number;
  readonly delivered_ends: number;
  readonly dropped_active: number;
  readonly dropped_buffer: number;
  readonly missing_samples: number;
  readonly pending_after: number;
  readonly sequence_gaps: number;
}
