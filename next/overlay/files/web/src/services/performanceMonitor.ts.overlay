import type { UiResponseLabels } from "../uiResponseLabels";
import type { StallContext } from "../stallContext";
import { noteObservedStall } from "../stallContext";
import {
  isRecordable,
  LabelSetHistograms,
  type PerformanceHistogram,
  type PerformanceObservation,
} from "./performanceHistograms";
export { performanceBounds } from "./performanceHistograms";

export interface PerformanceOperationDefinition {
  readonly metric: string;
  readonly label: string;
  readonly milestones: Readonly<Record<string, string>>;
  readonly intervalsToEnd?: Readonly<Record<string, string>>;
  /** Milestones that only a Controller with `performance_aggregation_v1`
   * admits. Every other monitor drops the mark, never the sample. */
  readonly aggregatedOnly?: readonly string[];
}

/** Versioned product measurements. Milestones describe application work. */
export const performanceOperations = {
  "main_thread_stall": {
    metric: "cowboy.client.performance.main_thread_stall.duration",
    label: "Main-thread stall",
    milestones: { boot: "boot", active: "active", context: "context", observed: "observed" },
  },
  "ui.response": { metric: "cowboy.client.performance.ui_response.duration", label: "UI response", milestones: { paint: "paint", ready: "ready" } },
  "session.switch": {
    metric: "cowboy.client.performance.session_switch.duration",
    label: "Session switch",
    milestones: {
      transcript_shell_committed: "shell",
      first_screen_rows_committed: "first_screen",
      history_committed: "history",
      paint: "paint",
    },
    aggregatedOnly: ["paint"],
  },
  "transcript.scrollback": {
    metric: "cowboy.client.performance.transcript_scrollback.duration",
    label: "Transcript scrollback",
    milestones: { scrollback_page_applied: "page" },
    intervalsToEnd: { scrollback_page_applied: "mount_wait" },
  },
  "prompt.input": {
    metric: "cowboy.client.performance.prompt_input.duration",
    label: "Prompt input",
    milestones: { typing_frame: "typing_frame", ime_frame: "ime_frame" },
  },
  "prompt.long_input": {
    metric: "cowboy.client.performance.prompt_long_input.duration",
    label: "Long Prompt input",
    milestones: {
      event_timing: "event_timing",
      input_delay: "input_delay",
      input_delay_blocked: "input_delay_blocked",
      input_delay_unblocked: "input_delay_unblocked",
      handlers: "handlers",
      presentation: "presentation",
      keydown: "keydown",
    },
    aggregatedOnly: [
      "input_delay_blocked", "input_delay_unblocked", "handlers", "presentation", "keydown",
    ],
  },
  "transcript.stream": {
    metric: "cowboy.client.performance.transcript_stream.duration",
    label: "Visible Transcript stream",
    milestones: {
      peak_long_animation_frame: "peak_long_animation_frame",
      peak_attributed_script: "peak_attributed_script",
      peak_webkit_frame_gap: "peak_webkit_frame_gap",
    },
  },
} as const satisfies Readonly<Record<string, PerformanceOperationDefinition>>;

export type PerformanceOperation = keyof typeof performanceOperations;
export type PerformanceMilestone = {
  [Operation in PerformanceOperation]: keyof (typeof performanceOperations)[Operation]["milestones"];
}[PerformanceOperation];
export type PerformanceOutcome = "completed" | "superseded" | "failed" | "cancelled" | "timeout";
export type PerformanceSurface = "desktop" | "mobile" | "tablet";
export type PerformanceSource = "memory" | "replica" | "network" | "unknown";
export type PerformanceHandle = object;

export interface PerformanceMonitor {
  readonly enabled: boolean;
  /** `target` names a session for a monitor that the page of the new service
   * installs. No sample of this module contains it. */
  begin(operation: PerformanceOperation, surface: PerformanceSurface, target?: string): PerformanceHandle | null;
  /** A conversation stands on the screen, with or without a switch before it. */
  presented?(target: string, source?: "replica" | "live"): void;
  mark(handle: PerformanceHandle, milestone: PerformanceMilestone, measuredMs?: number): void;
  attributeSource(handle: PerformanceHandle, source: PerformanceSource): void;
  end(handle: PerformanceHandle, outcome: PerformanceOutcome, measuredMs?: number): void;
  attributeUiResponse?(handle: PerformanceHandle, labels: UiResponseLabels): void;
  attributeStall?(handle: PerformanceHandle, context: StallContext): void;
  /** Keep a completed operation's start and labels for one milestone that is
   * only observable after its end. Undefined when it cannot be admitted. */
  trail?(handle: PerformanceHandle, milestone: PerformanceMilestone): (() => void) | undefined;
  /** Count a value that belongs to no begun operation. It never changes the
   * begun/ended/dropped/pending counters. */
  observe?(
    operation: PerformanceOperation,
    surface: PerformanceSurface,
    milestone: PerformanceMilestone,
    measuredMs: number,
  ): void;
  reset(): void;
}

export interface PerformanceSample {
  readonly version: 1;
  readonly operation: PerformanceOperation;
  readonly surface: PerformanceSurface;
  readonly outcome: PerformanceOutcome;
  readonly durationMs: number;
  readonly source?: PerformanceSource;
  readonly stallContext?: StallContext;
  readonly uiResponse?: UiResponseLabels;
  readonly milestones: Readonly<Partial<Record<PerformanceMilestone, number>>>;
}

export const noopPerformanceMonitor: PerformanceMonitor = {
  enabled: false,
  begin: () => null,
  mark() {},
  attributeSource() {},
  end() {},
  reset() {},
};

/** The pilot is deliberately memory-only. Read and drain it off the interaction path. */
export interface BufferedPerformanceMonitor extends PerformanceMonitor {
  readonly pending: number;
  readonly revision: number;
  coverage(operation: PerformanceOperation): PerformanceCoverage;
  pendingFor(operation: PerformanceOperation): number;
  drain(
    limit?: number,
    operation?: PerformanceOperation,
  ): { samples: PerformanceSample[]; dropped: number };
  /** Equal label sets share one histogram; otherwise completed samples wait
   * in the bounded queue that every admitted Controller can receive. */
  readonly aggregated: boolean;
  /** Take one upload of an operation: up to `limit` label sets when
   * aggregated, otherwise the label sets of up to `limit` samples. */
  take(
    operation: PerformanceOperation,
    limit: number,
  ): { histograms: PerformanceHistogram[]; dropped: number };
  /** Reject new measurements in a signed-out provider lifetime. */
  seal(): void;
}

export interface PerformanceCoverage {
  begun: number;
  ended: number;
  droppedActive: number;
  droppedBuffer: number;
  pending: number;
}

const MAX_ACTIVE = 32;
const MAX_PENDING_PER_OPERATION = 32;
const operations = Object.keys(performanceOperations) as PerformanceOperation[];

/** Take one operation's oldest completed samples, preserving the order and
 * independent capacity of every other operation. Only idle drains scan. */
function takeSamples(
  samples: PerformanceSample[],
  limit: number,
  operation?: PerformanceOperation,
): PerformanceSample[] {
  if (operation === undefined) return samples.splice(0, limit);
  const batch: PerformanceSample[] = [];
  let remaining = 0;
  for (const sample of samples) {
    if (sample.operation === operation && batch.length < limit) batch.push(sample);
    else samples[remaining++] = sample;
  }
  samples.length = remaining;
  return batch;
}

interface ActiveOperation {
  operation: PerformanceOperation;
  surface: PerformanceSurface;
  started: number;
  source?: PerformanceSource;
  stallContext?: StallContext;
  uiResponse?: UiResponseLabels;
  milestones: Partial<Record<PerformanceMilestone, number>>;
}

function completedSample(
  entry: ActiveOperation,
  outcome: PerformanceOutcome,
  durationMs: number,
): PerformanceSample {
  return {
    version: 1,
    operation: entry.operation,
    surface: entry.surface,
    outcome,
    durationMs,
    milestones: entry.milestones,
    ...(entry.source ? { source: entry.source } : {}),
    ...(entry.stallContext ? { stallContext: entry.stallContext } : {}),
    ...(entry.uiResponse ? { uiResponse: entry.uiResponse } : {}),
  };
}

/** Only session switches carry a source label on the wire. */
function wireSample(sample: PerformanceSample): PerformanceSample {
  return sample.operation === "session.switch" && sample.source === undefined
    ? { ...sample, source: "unknown" }
    : sample;
}

/** Fold queued samples into the same label sets without any buffer bound. */
export function foldPerformanceSamples(
  operation: PerformanceOperation,
  samples: readonly PerformanceSample[],
): PerformanceHistogram[] {
  const rows = new LabelSetHistograms(Infinity, Infinity);
  for (const sample of samples) rows.add(performanceOperations[operation], wireSample(sample));
  return rows.take(Infinity).histograms;
}

/** Completed samples between two drains. `add` returns false at the bound. */
interface CompletedBuffer {
  readonly size: number;
  sizeOf(operation: PerformanceOperation): number;
  add(sample: PerformanceSample): boolean;
  take(
    operation: PerformanceOperation,
    limit: number,
  ): { histograms: PerformanceHistogram[]; ends: number };
  clear(): void;
}

function sampleQueue() {
  const samples: PerformanceSample[] = [];
  const sizes = new Map<PerformanceOperation, number>();
  const drain = (limit: number, operation?: PerformanceOperation): PerformanceSample[] => {
    const batch = takeSamples(samples, limit, operation);
    for (const { operation } of batch) sizes.set(operation, (sizes.get(operation) ?? 1) - 1);
    return batch;
  };
  return {
    get size() {
      return samples.length;
    },
    sizeOf: (operation: PerformanceOperation) => sizes.get(operation) ?? 0,
    add(sample: PerformanceSample) {
      const size = sizes.get(sample.operation) ?? 0;
      if (size >= MAX_PENDING_PER_OPERATION) return false;
      sizes.set(sample.operation, size + 1);
      samples.push(sample);
      return true;
    },
    drain,
    take(operation: PerformanceOperation, limit: number) {
      const batch = drain(limit, operation);
      return { histograms: foldPerformanceSamples(operation, batch), ends: batch.length };
    },
    clear() {
      samples.length = 0;
      sizes.clear();
    },
  } satisfies CompletedBuffer & Record<string, unknown>;
}

function labelSetStore() {
  const stores = Object.fromEntries(
    operations.map((operation) => [operation, new LabelSetHistograms()]),
  ) as Record<PerformanceOperation, LabelSetHistograms>;
  return {
    get size() {
      return operations.reduce((size, operation) => size + stores[operation].size, 0);
    },
    sizeOf: (operation: PerformanceOperation) => stores[operation].size,
    add: (sample: PerformanceSample) =>
      stores[sample.operation].add(performanceOperations[sample.operation], wireSample(sample)),
    observe(
      operation: PerformanceOperation,
      milestone: PerformanceMilestone,
      labels: PerformanceObservation,
      ms: number,
    ) {
      const definition: PerformanceOperationDefinition = performanceOperations[operation];
      return stores[operation].observe(definition.milestones[milestone]!, labels, ms);
    },
    take: (operation: PerformanceOperation, limit: number) => stores[operation].take(limit),
    clear() {
      for (const operation of operations) stores[operation].clear();
    },
  } satisfies CompletedBuffer & Record<string, unknown>;
}

function admits(
  operation: PerformanceOperation,
  milestone: PerformanceMilestone,
  aggregated: boolean,
): boolean {
  const definition: PerformanceOperationDefinition = performanceOperations[operation];
  return (
    Object.hasOwn(definition.milestones, milestone) &&
    (aggregated || !definition.aggregatedOnly?.includes(milestone))
  );
}

export function createPerformanceMonitor(
  now = () => performance.now(),
  { aggregated = false }: { aggregated?: boolean } = {},
): BufferedPerformanceMonitor {
  const active = new Map<PerformanceHandle, ActiveOperation>();
  const queue = sampleQueue();
  const aggregates = labelSetStore();
  const completed: CompletedBuffer = aggregated ? aggregates : queue;
  const stats = Object.fromEntries(
    operations.map((operation) => [
      operation,
      { begun: 0, ended: 0, droppedActive: 0, droppedBuffer: 0, pending: 0 },
    ]),
  ) as Record<PerformanceOperation, PerformanceCoverage>;
  let revision = 0;
  let dropped = 0;
  let sealed = false;
  // Late milestones of a reset lifetime must not enter the next one.
  let lifetime = 0;
  const observe = (
    operation: PerformanceOperation,
    milestone: PerformanceMilestone,
    labels: PerformanceObservation,
    ms: number,
  ): void => {
    if (sealed || !aggregated || !admits(operation, milestone, true)) return;
    if (aggregates.observe(operation, milestone, labels, ms)) revision++;
    else dropped++;
  };
  const takeDropped = (): number => {
    const count = dropped;
    dropped = 0;
    return count;
  };
  return {
    aggregated,
    get enabled() {
      return !sealed;
    },
    seal() {
      sealed = true;
    },
    get pending() {
      return completed.size;
    },
    get revision() {
      return revision;
    },
    coverage(operation) {
      return { ...stats[operation] };
    },
    pendingFor(operation) {
      return completed.sizeOf(operation);
    },
    begin(operation, surface) {
      if (sealed) return null;
      revision++;
      const counters = stats[operation];
      counters.begun++;
      if (active.size >= MAX_ACTIVE) {
        dropped++;
        counters.droppedActive++;
        return null;
      }
      counters.pending++;
      const handle = {};
      active.set(handle, { operation, surface, started: now(), milestones: {} });
      return handle;
    },
    mark(handle, milestone, measuredMs) {
      const entry = active.get(handle);
      if (!entry || !admits(entry.operation, milestone, aggregated)) return;
      entry.milestones[milestone] ??= measuredMs ?? now() - entry.started;
    },
    attributeSource(handle, source) {
      const entry = active.get(handle);
      // The first usable source wins. Refreshing a replica with live history
      // is a separate event and does not change the original switch latency.
      if (entry?.operation === "session.switch") entry.source ??= source;
    },
    attributeUiResponse(handle, labels) {
      const entry = active.get(handle);
      if (entry?.operation === "ui.response") entry.uiResponse = labels;
    },
    attributeStall(handle, context) {
      const entry = active.get(handle);
      if (entry?.operation === "main_thread_stall") entry.stallContext = context;
    },
    end(handle, outcome, measuredMs) {
      const entry = active.get(handle);
      if (!entry) return;
      active.delete(handle);
      revision++;
      const counters = stats[entry.operation];
      counters.ended++;
      const sample = completedSample(entry, outcome, measuredMs ?? now() - entry.started);
      if (!completed.add(sample)) {
        dropped++;
        counters.droppedBuffer++;
        counters.pending--;
      } else if (aggregated && !isRecordable(sample.durationMs)) {
        // Such a sample has no end to deliver. It is not pending but missing,
        // exactly as the queued form reports it after its drain.
        counters.pending--;
      }
    },
    trail(handle, milestone) {
      const entry = active.get(handle);
      if (!entry || !aggregated || !admits(entry.operation, milestone, true)) return undefined;
      const born = lifetime;
      return () => {
        if (born !== lifetime) return;
        const labels = wireSample(completedSample(entry, "completed", 0));
        observe(entry.operation, milestone, labels, now() - entry.started);
      };
    },
    observe(operation, surface, milestone, measuredMs) {
      observe(operation, milestone, { surface, outcome: "completed" }, measuredMs);
    },
    reset() {
      active.clear();
      completed.clear();
      lifetime++;
      for (const counters of Object.values(stats)) counters.pending = 0;
      dropped = 0;
    },
    drain(limit = queue.size, operation) {
      const samples = queue.drain(limit, operation);
      for (const { operation } of samples) stats[operation].pending--;
      return { samples, dropped: takeDropped() };
    },
    take(operation, limit) {
      const { histograms, ends } = completed.take(operation, limit);
      stats[operation].pending -= ends;
      return { histograms, dropped: takeDropped() };
    },
  };
}

export const MAIN_THREAD_STALL_THRESHOLD_MS = 50;
const MAIN_THREAD_STALL_BOOT_MS = 10_000;

export function recordMainThreadStall(monitor: PerformanceMonitor, startedMs: number, durationMs: number, surface: PerformanceSurface = "desktop", context?: StallContext): void {
  if (!Number.isFinite(startedMs) || !Number.isFinite(durationMs) || durationMs < MAIN_THREAD_STALL_THRESHOLD_MS) return;
  const handle = monitor.begin("main_thread_stall", surface);
  if (!handle) return;
  monitor.mark(handle, startedMs < MAIN_THREAD_STALL_BOOT_MS ? "boot" : "active", durationMs);
  if (context) {
    monitor.attributeStall?.(handle, context);
    monitor.mark(handle, "context", durationMs);
    if (durationMs >= 500) monitor.mark(handle, "observed", durationMs);
  }
  monitor.end(handle, "completed", durationMs);
}

/** Keep legacy counters/durations for exactly the observations that the
 * currently admitted local collector did not own. The fallback timer and
 * browser entry observer use this same routing decision. */
export function routeObservedStalls(
  entries: readonly { startTime: number; duration: number }[],
  record: (startedMs: number, durationMs: number) => boolean,
  legacy: (name: "long_task_count" | "long_task_duration_ms", value: number) => void,
): void {
  let count = 0;
  for (const entry of entries) {
    noteObservedStall(entry.startTime, entry.duration);
    if (record(entry.startTime, entry.duration)) continue;
    count++;
    legacy("long_task_duration_ms", entry.duration);
  }
  if (count > 0) legacy("long_task_count", count);
}
