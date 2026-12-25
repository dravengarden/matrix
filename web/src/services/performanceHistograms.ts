// Bounded in-memory histograms, one per complete closed label set. A burst of
// equal observations costs counter updates instead of queue slots.
import type { StallContext } from "../stallContext";
import type { UiResponseLabels } from "../uiResponseLabels";
import type {
  PerformanceOperationDefinition,
  PerformanceOutcome,
  PerformanceSample,
  PerformanceSource,
  PerformanceSurface,
} from "./performanceMonitor";

export const performanceBounds = [
  0.005, 0.01, 0.016, 0.033, 0.05, 0.075, 0.1, 0.15, 0.2, 0.25, 0.3, 0.4, 0.5, 0.75, 1, 2.5, 5, 10,
  30, 60, 120,
];
const MAX_SECONDS = 1800;

/** Distinct outcome-level (`end`) label sets of one operation. One quiet
 * WebKit turn carries this many points, so every turn delivers all completed
 * samples and the pending counter on the wire holds only active operations. */
export const MAX_END_LABEL_SETS = 16;
/** All label sets of one operation, milestones included. */
export const MAX_LABEL_SETS = 96;

/** One OTLP histogram point before serialization. */
export interface PerformanceHistogram {
  readonly surface: PerformanceSurface;
  readonly milestone: string;
  readonly outcome: PerformanceOutcome;
  readonly source: PerformanceSource | undefined;
  readonly stallContext: StallContext | undefined;
  readonly uiResponse: UiResponseLabels | undefined;
  readonly buckets: number[];
  count: number;
  sum: number;
}

export type PerformanceObservation = Pick<
  PerformanceSample,
  "surface" | "outcome" | "source" | "stallContext" | "uiResponse"
>;

export function isRecordable(milliseconds: number): boolean {
  return milliseconds >= 0 && milliseconds <= MAX_SECONDS * 1000;
}

/** Only the context milestones carry the stall labels on the wire. */
function hasStallContext(milestone: string): boolean {
  return milestone === "context" || milestone === "observed";
}

function labelKey(
  milestone: string,
  { surface, outcome, source, stallContext: stall, uiResponse: ui }: PerformanceObservation,
): string {
  let key = `${milestone}/${outcome}/${surface}/${source ?? ""}`;
  if (ui) key += `/${ui.kind}/${ui.trigger}`;
  if (stall && hasStallContext(milestone))
    key += `/${stall.interaction}/${stall.mounted}/${stall.ws_messages}/${stall.react_commits}/${stall.stream}/${stall.visibility}/${stall.detector}`;
  return key;
}

export class LabelSetHistograms {
  private readonly rows = new Map<string, PerformanceHistogram>();
  private endSets = 0;

  constructor(
    private readonly maxSets = MAX_LABEL_SETS,
    private readonly maxEndSets = MAX_END_LABEL_SETS,
  ) {}

  get size(): number {
    return this.rows.size;
  }

  /** Record a completed sample whole or, without room for one of its label
   * sets, not at all: a partly kept sample would skew its milestones. */
  add(definition: PerformanceOperationDefinition, sample: PerformanceSample): boolean {
    const points: { milestone: string; key: string; ms: number }[] = [];
    let fresh = 0;
    let freshEnd = 0;
    const point = (milestone: string, ms: number): void => {
      if (!isRecordable(ms)) return;
      const key = labelKey(milestone, sample);
      if (!this.rows.has(key)) {
        fresh++;
        if (milestone === "end") freshEnd++;
      }
      points.push({ milestone, key, ms });
    };
    point("end", sample.durationMs);
    for (const [mark, ms] of Object.entries(sample.milestones)) {
      const milestone = definition.milestones[mark];
      if (milestone === undefined) continue;
      point(milestone, ms);
      const interval = definition.intervalsToEnd?.[mark];
      if (interval) point(interval, sample.durationMs - ms);
    }
    if (this.rows.size + fresh > this.maxSets || this.endSets + freshEnd > this.maxEndSets)
      return false;
    for (const { milestone, key, ms } of points) this.count(milestone, key, sample, ms);
    return true;
  }

  /** Add one milestone value outside a sample; it never counts as an end. */
  observe(milestone: string, labels: PerformanceObservation, ms: number): boolean {
    if (!isRecordable(ms)) return false;
    const key = labelKey(milestone, labels);
    if (!this.rows.has(key) && this.rows.size >= this.maxSets) return false;
    this.count(milestone, key, labels, ms);
    return true;
  }

  private count(
    milestone: string,
    key: string,
    labels: PerformanceObservation,
    milliseconds: number,
  ): void {
    let row = this.rows.get(key);
    if (!row) {
      row = {
        surface: labels.surface,
        milestone,
        outcome: labels.outcome,
        source: labels.source,
        stallContext: hasStallContext(milestone) ? labels.stallContext : undefined,
        uiResponse: labels.uiResponse,
        buckets: performanceBounds.map(() => 0).concat(0),
        count: 0,
        sum: 0,
      };
      this.rows.set(key, row);
      if (milestone === "end") this.endSets++;
    }
    const seconds = milliseconds / 1000;
    let index = 0;
    while (index < performanceBounds.length && seconds > performanceBounds[index]!) index++;
    row.buckets[index] = row.buckets[index]! + 1;
    row.count++;
    row.sum += seconds;
  }

  /** Remove up to `limit` label sets, completed ends first, then milestones
   * in first-seen order. A label set is always taken with its whole count. */
  take(limit: number): { histograms: PerformanceHistogram[]; ends: number } {
    const histograms: PerformanceHistogram[] = [];
    let ends = 0;
    for (const end of [true, false]) {
      for (const [key, row] of this.rows) {
        if (histograms.length >= limit) break;
        if ((row.milestone === "end") !== end) continue;
        this.rows.delete(key);
        histograms.push(row);
        if (end) {
          ends += row.count;
          this.endSets--;
        }
      }
    }
    return { histograms, ends };
  }

  clear(): void {
    this.rows.clear();
    this.endSets = 0;
  }
}
