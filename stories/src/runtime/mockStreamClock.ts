/**
 * Scheduler for the mock server's streamed events. Every delayed protocol
 * event goes through it so a reviewer can change the stream speed, pause the
 * stream, and release held events one at a time.
 */
export interface StreamHandle {
  readonly id: number;
}

interface Entry {
  readonly id: number;
  readonly fn: () => void;
  /** Remaining delay in ms (already scaled by the speed when scheduled). */
  remaining: number;
  startedAt: number;
  timer: ReturnType<typeof setTimeout> | null;
}

export type StreamSpeed = "slow" | "normal" | "fast";

const SPEED_FACTOR: Record<StreamSpeed, number> = {
  slow: 4,
  normal: 1,
  fast: 0.25,
};

export class MockStreamClock {
  private seq = 1;
  private factor = 1;
  private paused = false;
  private readonly entries = new Map<number, Entry>();

  get isPaused(): boolean {
    return this.paused;
  }

  get pendingCount(): number {
    return this.entries.size;
  }

  setSpeed(speed: StreamSpeed): void {
    this.factor = SPEED_FACTOR[speed];
  }

  schedule(delayMs: number, fn: () => void): StreamHandle {
    const entry: Entry = {
      id: this.seq++,
      fn,
      remaining: Math.max(0, delayMs * this.factor),
      startedAt: Date.now(),
      timer: null,
    };
    this.entries.set(entry.id, entry);
    if (!this.paused) this.arm(entry);
    return { id: entry.id };
  }

  cancel(handle: StreamHandle): void {
    const entry = this.entries.get(handle.id);
    if (!entry) return;
    if (entry.timer !== null) clearTimeout(entry.timer);
    this.entries.delete(handle.id);
  }

  pause(): void {
    if (this.paused) return;
    this.paused = true;
    const now = Date.now();
    for (const entry of this.entries.values()) {
      if (entry.timer === null) continue;
      clearTimeout(entry.timer);
      entry.timer = null;
      entry.remaining = Math.max(0, entry.remaining - (now - entry.startedAt));
    }
  }

  play(): void {
    if (!this.paused) return;
    this.paused = false;
    for (const entry of this.entries.values()) this.arm(entry);
  }

  /** Run the next held event now. Returns false when nothing is pending. */
  step(): boolean {
    let next: Entry | undefined;
    for (const entry of this.entries.values()) {
      if (
        !next ||
        entry.remaining < next.remaining ||
        (entry.remaining === next.remaining && entry.id < next.id)
      ) {
        next = entry;
      }
    }
    if (!next) return false;
    this.fire(next);
    return true;
  }

  private arm(entry: Entry): void {
    entry.startedAt = Date.now();
    entry.timer = setTimeout(() => this.fire(entry), entry.remaining);
  }

  private fire(entry: Entry): void {
    if (!this.entries.has(entry.id)) return;
    if (entry.timer !== null) clearTimeout(entry.timer);
    this.entries.delete(entry.id);
    entry.fn();
  }
}
