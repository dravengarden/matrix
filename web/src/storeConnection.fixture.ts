import { PRODUCT_SYNC_SUBPROTOCOL } from "./productSyncDatabase.ts";

export class FakeSocket extends EventTarget {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSING = 2;
  static CLOSED = 3;
  static all: FakeSocket[] = [];
  readyState = FakeSocket.CONNECTING;
  protocol = "";
  sent: string[] = [];
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  constructor(public url: string, public protocols: string[]) {
    super();
    FakeSocket.all.push(this);
  }
  send(data: string): void {
    this.sent.push(data);
  }
  close(): void {
    this.readyState = FakeSocket.CLOSED;
  }
  /** The server accepts the upgrade with the product sync subprotocol. */
  accept(): void {
    this.readyState = FakeSocket.OPEN;
    this.protocol = PRODUCT_SYNC_SUBPROTOCOL;
    this.onopen?.(new Event("open"));
  }
  /** The server sends one Outbound frame. */
  receive(frame: unknown): void {
    this.onmessage?.({ data: JSON.stringify(frame) } as MessageEvent);
  }
  /** The server ends this socket. */
  drop(code = 1006, wasClean = false): void {
    this.readyState = FakeSocket.CLOSED;
    this.onclose?.({ code, wasClean, reason: "" } as CloseEvent);
  }
}

// Virtual timer clock so backoff and capacity-retry delays are verified at
// their exact millisecond boundaries without sleeping 10+ real seconds per run.
const realSetTimeout = globalThis.setTimeout.bind(globalThis);
const realDateNow = Date.now.bind(Date);
export let virtualNow = 1_700_000_000_000;
let nextTimerId = 1;
const pendingTimers = new Map<number, { due: number; fn: () => void }>();

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 6; i++) {
    await new Promise<void>((resolve) => {
      realSetTimeout(resolve, 0);
    });
  }
}

async function advanceTime(ms: number): Promise<void> {
  const target = virtualNow + ms;
  await flushMicrotasks();
  while (true) {
    let earliestId: number | undefined;
    let earliestDue = Infinity;
    for (const [id, entry] of pendingTimers) {
      if (entry.due <= target && entry.due < earliestDue) {
        earliestDue = entry.due;
        earliestId = id;
      }
    }
    if (earliestId === undefined) break;
    const entry = pendingTimers.get(earliestId)!;
    pendingTimers.delete(earliestId);
    virtualNow = Math.max(virtualNow, entry.due);
    entry.fn();
    await flushMicrotasks();
  }
  virtualNow = target;
  await flushMicrotasks();
}

export function installVirtualClock(): void {
  const globals = globalThis as Record<string, unknown>;
  globals.Date = Object.assign(Date, { now: () => virtualNow });
  globals.setTimeout = ((callback: (...args: unknown[]) => void, delay = 0, ...args: unknown[]) => {
    const id = nextTimerId++;
    const due = virtualNow + Math.max(0, Number(delay) || 0);
    pendingTimers.set(id, { due, fn: () => callback(...args) });
    return id as unknown as ReturnType<typeof setTimeout>;
  }) as typeof setTimeout;
  globals.clearTimeout = ((handle: unknown) => {
    pendingTimers.delete(Number(handle));
  }) as typeof clearTimeout;
}

export async function until(condition: () => boolean, timeoutMs = 3000): Promise<void> {
  const deadline = realDateNow() + timeoutMs;
  while (!condition()) {
    if (realDateNow() > deadline) throw new Error("condition not reached");
    await new Promise((resolve) => realSetTimeout(resolve, 2));
  }
}
export const settle = (ms: number): Promise<void> => advanceTime(ms);

/** Real time passes between resumes; the policy reads performance.now(). */
let extra = 1_000_000;
export async function withClock(run: (advance: (ms: number) => Promise<void>) => Promise<void>): Promise<void> {
  const real = performance.now.bind(performance);
  performance.now = () => real() + extra;
  try {
    await run(async (ms) => {
      extra += ms;
      await settle(ms);
    });
  } finally {
    performance.now = real;
  }
}
