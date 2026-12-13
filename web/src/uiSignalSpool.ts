// Idle-only storage and immutable upload receipts. Hot-path producers never
// touch this module's persistence, serialization, clocks or network.
import type { UiTelemetryRecord, UiTelemetryBatchPayload } from "./uiTelemetry";
import { SignalCodes } from "./signalCodes.generated";
import { newUuid } from "./uuid";
import { epochOrder, type SignalPageFence } from "./uiSignalFence";
export type SignalIdentity = Pick<UiTelemetryBatchPayload, "platform" | "surface" | "build">;
export type DropCause =
  | "invalid_spool"
  | "overflow"
  | "expired"
  | "oversized"
  | "rejected"
  | "rate_limit"
  | "memory_unload"
  | "otlp_retry_exhausted"
  | "otlp_rejected"
  | "otlp_overflow"
  | "otlp_receipt_invalid";
export interface SpoolItem {
  id: string;
  event: UiTelemetryRecord;
  identity: SignalIdentity;
  bytes: number;
}
export interface SpoolBatch {
  id: string;
  body: string;
  count: number;
  born: number;
  bytes: number;
  attempts: number;
  next: number;
  reportsOnly: boolean;
}
export interface SpoolState {
  version: 1;
  epoch?: string;
  items: SpoolItem[];
  batch: SpoolBatch | null;
  seen: string[];
  drops: Partial<Record<DropCause, number>>;
}
export interface SpoolCache {
  load(): Promise<SpoolState | null>;
  update(merge: (stored: SpoolState | null) => SpoolState | null): Promise<void>;
  discard(): Promise<void>;
}
export interface BoundSpool {
  key: string;
  cache: SpoolCache;
}
export interface SpoolLimits {
  count: number;
  bytes: number;
  ageMs: number;
  maxBatch: number;
  maxBodyBytes: number;
}
export const DEFAULT_SPOOL_LIMITS: SpoolLimits = {
  count: 2048,
  bytes: 2 * 1024 * 1024,
  ageMs: 7 * 86_400_000,
  maxBatch: 48,
  maxBodyBytes: 56 * 1024,
};
export function emptySpool(): SpoolState {
  return { version: 1, items: [], batch: null, seen: [], drops: {} };
}
export function spoolDrop(state: SpoolState, cause: DropCause, count: number): void {
  if (count > 0) state.drops[cause] = (state.drops[cause] ?? 0) + count;
}
const encoder = new TextEncoder();
export function spoolItem(event: UiTelemetryRecord, identity: SignalIdentity): SpoolItem {
  return {
    id: newUuid(),
    event,
    identity,
    bytes: encoder.encode(JSON.stringify(event)).byteLength + 256,
  };
}
function low(event: UiTelemetryRecord): boolean {
  return event.level === "debug" || event.level === "info";
}
/** A retry is one indivisible eviction candidate. Its highest-severity
 * observation determines priority, including batches made by older pages. */
function lowRetry(state: SpoolState, maxBodyBytes: number): boolean {
  const batch = state.batch;
  if (!batch) return false;
  try {
    if (batch.body.length > maxBodyBytes) throw new Error("oversized retry");
    const payload = JSON.parse(batch.body) as UiTelemetryBatchPayload;
    if (!Array.isArray(payload.events) || payload.events.length !== batch.count)
      throw new Error("invalid retry");
    return payload.events.every(low);
  } catch (error) {
    // Corrupt persistent state is not a high-priority observation.
    spoolDrop(state, "invalid_spool", batch.count);
    state.batch = null;
    return false;
  }
}
function safeState(state: SpoolState | null): SpoolState {
  if (!state) return emptySpool();
  if (
    state.version !== 1 ||
    !Array.isArray(state.items) ||
    state.items.length > 4096 ||
    !Array.isArray(state.seen) ||
    !state.drops ||
    (state.batch && typeof state.batch.body !== "string")
  ) {
    const fresh = emptySpool();
    spoolDrop(
      fresh,
      "invalid_spool",
      Array.isArray(state.items) ? Math.max(1, state.items.length) : 1,
    );
    return fresh;
  }
  return state;
}
export function trimSpool(state: SpoolState, limits: SpoolLimits, now: number): void {
  const cutoff = now - limits.ageMs;
  if (state.batch && state.batch.born < cutoff) {
    spoolDrop(state, "expired", state.batch.count);
    state.batch = null;
  }
  const previous = state.items.length;
  state.items = state.items
    .sort((a, b) => a.event.ts_ms - b.event.ts_ms)
    .filter((item) => item.event.ts_ms >= cutoff);
  spoolDrop(state, "expired", previous - state.items.length);
  let retryLow: boolean | undefined;
  let bytes = state.items.reduce((n, item) => n + item.bytes, state.batch?.bytes ?? 0);
  while (state.items.length + (state.batch?.count ?? 0) > limits.count || bytes > limits.bytes) {
    // Never edit a retry's body or id. Compare the *whole batch* with pending
    // records: low severity first, then oldest within that priority.
    const lowIndex = state.items.findIndex((item) => low(item.event));
    const index = lowIndex < 0 ? 0 : lowIndex;
    const item = state.items[index];
    const batch = state.batch;
    if (batch) {
      retryLow ??= lowRetry(state, limits.maxBodyBytes);
      if (!state.batch) {
        bytes -= batch.bytes;
        continue;
      }
      if (
        !item ||
        (retryLow && lowIndex < 0) ||
        (retryLow === lowIndex >= 0 && batch.born <= item.event.ts_ms)
      ) {
        bytes -= batch.bytes;
        spoolDrop(state, "overflow", batch.count);
        state.batch = null;
        continue;
      }
    }
    if (!item) break;
    state.items.splice(index, 1);
    bytes -= item.bytes;
    spoolDrop(state, "overflow", 1);
  }
  state.seen = state.seen.slice(-8192);
}
export function appendSpool(
  state: SpoolState,
  items: SpoolItem[],
  limits: SpoolLimits,
  now: number,
): void {
  const seen = new Set(state.seen);
  for (const item of items) {
    if (seen.has(item.id)) continue;
    seen.add(item.id);
    state.seen.push(item.id);
    state.items.push(item);
  }
  trimSpool(state, limits, now);
}
export function dropEvent(
  cause: DropCause,
  count: number,
  now: number,
  channel: "ui" | "otlp" = "ui",
): UiTelemetryRecord {
  return {
    ts_ms: now,
    level: "warning",
    code: SignalCodes.SignalsClientDropped,
    msg: "client signal evidence lost",
    fields: { count, cause, channel },
  };
}
function sameIdentity(a: SignalIdentity, b: SignalIdentity): boolean {
  return a.build === b.build && a.platform === b.platform && a.surface === b.surface;
}
export function prepareSpoolBatch(
  state: SpoolState,
  limits: SpoolLimits,
  now: number,
  identity: SignalIdentity,
  principal: string,
): SpoolBatch | null {
  trimSpool(state, limits, now);
  if (state.batch) return state.batch;
  // Counted losses travel with the next admitted upload. Keep them in the
  // same immutable retry body as the evidence until its receipt.
  const dropItems = Object.entries(state.drops).map(([cause, count]) =>
    spoolItem(dropEvent(cause as DropCause, count, now), state.items[0]?.identity ?? identity),
  );
  state.drops = {};
  state.items.unshift(...dropItems);
  trimSpool(state, limits, now);
  const first = state.items[0];
  if (!first) return null;
  const batchId = newUuid();
  const emptyEnvelope = JSON.stringify({
    ...first.identity,
    batch_id: batchId,
    principal,
    events: [],
  });
  const suffix = "]}";
  const prefix = emptyEnvelope.slice(0, -suffix.length);
  let totalBytes = encoder.encode(emptyEnvelope).byteLength;
  const encodedEvents: string[] = [];
  let reportsOnly = true;
  const selected = new Set<string>();
  let born = now;
  for (const item of state.items) {
    if (encodedEvents.length >= limits.maxBatch || !sameIdentity(first.identity, item.identity))
      continue;
    const eventJson = JSON.stringify(item.event);
    const eventBytes = encoder.encode(eventJson).byteLength;
    const addedBytes = (encodedEvents.length > 0 ? 1 : 0) + eventBytes;
    if (totalBytes + addedBytes > limits.maxBodyBytes) {
      if (!encodedEvents.length) {
        selected.add(item.id);
        spoolDrop(state, "oversized", 1);
        continue;
      }
      break;
    }
    encodedEvents.push(eventJson);
    totalBytes += addedBytes;
    if (item.event.code !== SignalCodes.SignalsClientDropped) reportsOnly = false;
    selected.add(item.id);
    born = Math.min(born, item.event.ts_ms);
  }
  state.items = state.items.filter((item) => !selected.has(item.id));
  if (!encodedEvents.length) return null;
  const encoded = `${prefix}${encodedEvents.join(",")}${suffix}`;
  state.batch = {
    id: batchId,
    body: encoded,
    count: encodedEvents.length,
    born,
    bytes: totalBytes,
    attempts: 0,
    next: 0,
    reportsOnly,
  };
  return state.batch;
}
export function settleSpoolBatch(
  state: SpoolState,
  id: string,
  outcome: "accepted" | "transient" | "rejected",
  now: number,
): void {
  if (state.batch?.id !== id) return;
  if (outcome === "transient") {
    state.batch.attempts = Math.min(10, state.batch.attempts + 1);
    state.batch.next = now + Math.min(60_000, 1000 * 2 ** state.batch.attempts);
    return;
  }
  if (outcome === "rejected" && !state.batch.reportsOnly)
    spoolDrop(state, "rejected", state.batch.count);
  state.batch = null;
}

/** A single cache update is the merge/settlement transaction across tabs.
 * Failed IDB writes retain their immutable item ids in the memory fallback. */
export class SignalSpoolFencedError extends Error {}

export class SignalSpool {
  private memory = emptySpool();
  private bound: BoundSpool | undefined;
  lastFailure: unknown;
  constructor(
    private readonly limits: SpoolLimits,
    private readonly now: () => number,
    private readonly open?: () => Promise<BoundSpool | null>,
    private readonly fence?: SignalPageFence,
  ) {}
  private lastPersistentPending = 0;
  private cleanupCache: SpoolCache | undefined;
  private persistentDrops = false;
  get hasWork(): boolean {
    return this.pending > 0 || this.persistentDrops || Object.keys(this.memory.drops).length > 0;
  }
  get pending(): number {
    return this.memory.items.length + (this.memory.batch?.count ?? 0) + this.lastPersistentPending;
  }
  get key(): string | undefined {
    return this.bound?.key;
  }
  private assertCurrent(): void {
    if (this.fence && !this.fence.current())
      throw new SignalSpoolFencedError("signal spool sealed");
  }
  private scoped(stored: SpoolState | null): SpoolState {
    this.assertCurrent();
    const state = safeState(stored);
    const epoch = this.fence?.epoch;
    if (!epoch) return state;
    if (state.epoch && state.epoch !== epoch) {
      const current = epochOrder(epoch),
        prior = epochOrder(state.epoch);
      if (current === undefined || prior === undefined || current <= prior)
        throw new SignalSpoolFencedError("newer signal spool epoch");
      return { ...emptySpool(), epoch };
    }
    if (!state.epoch && !this.fence?.allowLegacy) return { ...emptySpool(), epoch };
    state.epoch = epoch;
    return state;
  }
  async append(items: SpoolItem[]): Promise<"memory" | "persistent" | "unavailable"> {
    this.assertCurrent();
    appendSpool(this.memory, items, this.limits, this.now());
    if (!this.open) return "memory";
    try {
      this.bound ??= (await this.open()) ?? undefined;
      if (!this.bound) {
        this.lastFailure = new Error("storage unavailable");
        return "unavailable";
      }
      this.assertCurrent();
      this.cleanupCache = this.bound.cache;
      const pending = this.memory.items.slice();
      const drops = this.memory.drops;
      const retry = this.memory.batch;
      await this.bound.cache.update((stored) => {
        const state = this.scoped(stored);
        if (retry && !state.batch) state.batch = retry;
        // If another tab has a retry already, preserve fallback's records in
        // the memory lane until it can settle rather than change a batch id.
        if (retry && state.batch?.id !== retry.id) throw new Error("signal spool retry busy");
        for (const [cause, count] of Object.entries(drops))
          spoolDrop(state, cause as DropCause, count);
        appendSpool(state, pending, this.limits, this.now());
        this.persistentDrops = Object.keys(state.drops).length > 0;
        this.lastPersistentPending = state.items.length + (state.batch?.count ?? 0);
        return state;
      });
      this.assertCurrent();
      this.memory = emptySpool();
      return "persistent";
    } catch (error) {
      // Strict cache errors do not acknowledge or drop the queued evidence.
      this.lastFailure = error;
      this.bound = undefined;
      if (error instanceof SignalSpoolFencedError) throw error;
      this.assertCurrent();
      return "unavailable";
    }
  }
  async update(change: (state: SpoolState) => void): Promise<SpoolState> {
    this.assertCurrent();
    if (this.bound) {
      let next: SpoolState | undefined;
      await this.bound.cache.update((stored) => {
        next = this.scoped(stored);
        change(next);
        return next;
      });
      this.assertCurrent();
      if (!next) throw new Error("signal spool update was not committed");
      this.persistentDrops = Object.keys(next.drops).length > 0;
      this.lastPersistentPending = next.items.length + (next.batch?.count ?? 0);
      return next;
    }
    change(this.memory);
    return this.memory;
  }
  async clear(replacementEpoch?: string): Promise<void> {
    this.memory = emptySpool();
    const cache = this.cleanupCache;
    this.bound = undefined;
    this.cleanupCache = undefined;
    this.persistentDrops = false;
    this.lastPersistentPending = 0;
    if (cache) {
      const epoch = this.fence?.epoch;
      if (!epoch) await cache.discard();
      else
        await cache.update((stored) => {
          // A peer/new page may already own the replacement epoch. Never
          // let a delayed old-page cleanup delete its new records.
          if (stored?.epoch && stored.epoch !== epoch) return stored;
          return replacementEpoch ? { ...emptySpool(), epoch: replacementEpoch } : null;
        });
    }
  }
  memoryLoss(): number {
    return this.memory.items.length + (this.memory.batch?.count ?? 0);
  }
}
