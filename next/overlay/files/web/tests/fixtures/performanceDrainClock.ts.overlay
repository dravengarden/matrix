// A disposable browser clock for the actual capture owners, including their
// production periodic checks, fallback timers and the real transport retry
// queue. No acceleration seams in the production hot path are needed.
import { strict as assert } from "node:assert";
import { setImmediate } from "node:timers";
import { ProtobufMetricsSerializer } from "@opentelemetry/otlp-transformer";
import { startMainThreadStallCapture } from "../../src/mainThreadStalls";
import { OTLP_MAX_BODY } from "../../src/otelTransport";
import { startPerformanceCapture } from "../../src/performanceCapture";
import { decodePerformanceRequest, type PerformanceWireBatch } from "./performanceDrainWire";
import {
  createPerformanceMonitor,
  type PerformanceOperation,
} from "../../src/services/performanceMonitor";
import { installStallActivity, type StallContext } from "../../src/stallContext";
import { setUiTelemetryBusy } from "../../src/uiTelemetry";

interface Timer {
  at: number;
  kind: "check" | "idle" | "timeout";
  repeat?: number;
  fire(): void;
}

export class DrainClock {
  now = 0;
  idleBudget = 12;
  idleLateness = 0;
  readonly registrations: { kind: Timer["kind"]; at: number; delay: number }[] = [];
  readonly idleCallbacks: number[] = [];
  maxPendingIdle = 0;
  private nextId = 0;
  private readonly timers = new Map<number, Timer>();
  private readonly restore: (() => void)[] = [];

  replace(object: object, key: PropertyKey, value: unknown): void {
    const original = Object.getOwnPropertyDescriptor(object, key);
    Object.defineProperty(object, key, { value, configurable: true, writable: true });
    this.restore.push(() => {
      if (original) Object.defineProperty(object, key, original);
      else Reflect.deleteProperty(object, key);
    });
  }

  private add(timer: Timer, delay: number): number {
    const id = ++this.nextId;
    this.timers.set(id, timer);
    this.registrations.push({ kind: timer.kind, at: this.now, delay });
    this.maxPendingIdle = Math.max(this.maxPendingIdle, this.pendingIdle);
    return id;
  }

  get pendingIdle(): number {
    return [...this.timers.values()].filter((timer) => timer.kind === "idle").length;
  }
  get pendingTimers(): number {
    return this.timers.size;
  }
  get reservedTurns(): number {
    return this.registrations.filter(({ kind }) => kind === "idle").length;
  }

  constructor(nativeIdle: boolean) {
    this.replace(Date, "now", () => 1796976000000 + this.now);
    this.replace(performance, "now", () => this.now);
    this.replace(globalThis, "setInterval", (callback: () => void, delay: number) =>
      this.add({ at: this.now + delay, kind: "check", repeat: delay, fire: callback }, delay),
    );
    this.replace(globalThis, "setTimeout", (callback: () => void, delay: number) =>
      this.add(
        {
          at: this.now + delay + (delay === 1000 ? this.idleLateness : 0),
          kind: delay === 1000 ? "idle" : "timeout",
          fire: callback,
        },
        delay,
      ),
    );
    const cancel = (id: number) => this.timers.delete(id);
    this.replace(globalThis, "clearInterval", cancel);
    this.replace(globalThis, "clearTimeout", cancel);
    this.replace(
      globalThis,
      "requestIdleCallback",
      nativeIdle
        ? (callback: IdleRequestCallback, options?: IdleRequestOptions) => {
            assert.equal(options, undefined, "no forced idle deadline");
            return this.add(
              {
                at: this.now + 1 + this.idleLateness,
                kind: "idle",
                fire: () => callback({ didTimeout: false, timeRemaining: () => this.idleBudget }),
              },
              1,
            );
          }
        : undefined,
    );
    this.replace(globalThis, "cancelIdleCallback", nativeIdle ? cancel : undefined);
  }

  async advance(at: number): Promise<void> {
    assert(at >= this.now, "clock went backwards");
    for (;;) {
      const next = [...this.timers.entries()].sort((a, b) => a[1].at - b[1].at)[0];
      if (!next || next[1].at > at) break;
      const [id, timer] = next;
      this.now = timer.at;
      if (timer.repeat !== undefined) timer.at += timer.repeat;
      else this.timers.delete(id);
      if (timer.kind === "idle") this.idleCallbacks.push(this.now);
      timer.fire();
      // Settle genuine HTTP/OTLP response promises between simulated turns.
      await this.settle();
    }
    this.now = at;
    await this.settle();
  }

  async settle(): Promise<void> {
    await new Promise<void>((resolve) => setImmediate(resolve));
  }

  close(): void {
    for (const restore of this.restore.reverse()) restore();
  }
}

export interface WireRequest {
  url: string;
  body: Uint8Array;
  batch: PerformanceWireBatch;
  at: number;
  signal: AbortSignal;
}

export function okReceipt(): Response {
  return new Response(null, { status: 200, headers: { "content-type": "application/x-protobuf" } });
}

export function captureFixture(
  nativeIdle = false,
  {
    owners = "both",
    productionCadence = false,
    aggregated = false,
  }: {
    owners?: "both" | "stall" | "interaction";
    productionCadence?: boolean;
    aggregated?: boolean;
  } = {},
) {
  const clock = new DrainClock(nativeIdle);
  const page = new EventTarget();
  let visibility = "visible";
  let online = true;
  let admitted = true;
  let stallBusy = false;
  const document = Object.assign(new EventTarget(), {
    querySelector: () => ({ content: "cowboy-v1796976000" }),
  });
  Object.defineProperty(document, "visibilityState", { get: () => visibility });
  const navigator = {
    get onLine() {
      return online;
    },
  };
  clock.replace(globalThis, "document", document);
  clock.replace(globalThis, "navigator", navigator);
  clock.replace(globalThis, "window", page);
  clock.replace(globalThis, "addEventListener", page.addEventListener.bind(page));
  clock.replace(globalThis, "removeEventListener", page.removeEventListener.bind(page));

  const uninstall = installStallActivity({
    busy: () => stallBusy,
    activity() {},
    stream() {},
    message() {},
    commit() {},
  });
  const stallMonitor = createPerformanceMonitor(undefined, { aggregated });
  const interactionMonitor = createPerformanceMonitor(undefined, { aggregated });
  const requests: WireRequest[] = [];
  const delivered: PerformanceWireBatch[] = [];
  let response: (request: WireRequest) => Response | Promise<Response> = okReceipt;
  let inFlight = 0;
  let maxInFlight = 0;
  let serializations = 0;
  let afterSerialize = () => {};
  const errors: unknown[] = [];
  const serialize = ProtobufMetricsSerializer.serializeRequest.bind(ProtobufMetricsSerializer);
  clock.replace(
    ProtobufMetricsSerializer,
    "serializeRequest",
    (data: Parameters<typeof serialize>[0]) => {
      serializations++;
      const bytes = serialize(data);
      afterSerialize();
      return bytes;
    },
  );
  clock.replace(globalThis, "fetch", async (url: string, init: RequestInit) => {
    // A test file before this one can still read its dataset on a busy host.
    if (url === "/api/sync/dataset") throw new TypeError("offline");
    let request: WireRequest;
    try {
      assert(url.startsWith("/api/telemetry/v1/metrics?batch_id="));
      assert.equal(init.credentials, "same-origin");
      assert.equal(init.keepalive, false);
      assert.equal((init as RequestInit & { priority?: string }).priority, "low");
      assert(init.body instanceof Uint8Array);
      assert(init.signal && !init.signal.aborted);
      const body = init.body.slice();
      assert(body.byteLength <= OTLP_MAX_BODY, `oversized batch: ${body.byteLength}`);
      request = {
        url,
        body,
        batch: decodePerformanceRequest(body),
        at: clock.now,
        signal: init.signal,
      };
    } catch (error) {
      // Transport treats request exceptions as network failures. Don't let
      // a fixture decoding/assertion error masquerade as delivery loss.
      errors.push(error);
      throw error;
    }
    requests.push(request);
    inFlight++;
    maxInFlight = Math.max(inFlight, maxInFlight);
    try {
      const receipt = await response(request);
      if (receipt.status === 200 && !init.signal?.aborted) delivered.push(request.batch);
      return receipt;
    } finally {
      inFlight--;
    }
  });

  // Except for the sustained-rate test, hold the check cadence fixed even
  // before the fix, so each regression isolates the drain policy itself.
  const checks = productionCadence
    ? {}
    : {
        scheduleCheck(check: () => boolean) {
          const interval = setInterval(check, 30_000);
          return () => clearInterval(interval);
        },
      };
  const identity = { engine: "webkit", platform: "macos", surface: "desktop" } as const;
  const stall =
    owners !== "interaction"
      ? startMainThreadStallCapture({
          ...identity,
          ...checks,
          monitor: stallMonitor,
          admitted: () => admitted,
          onRefused: () => {
            throw new Error("unexpected refusal");
          },
        })
      : undefined;
  const interaction =
    owners !== "stall"
      ? startPerformanceCapture({
          ...identity,
          ...checks,
          monitor: interactionMonitor,
          uiResponse: false,
          onRefused: () => {
            throw new Error("unexpected refusal");
          },
        })
      : undefined;

  return {
    clock,
    stall,
    interaction,
    requests,
    delivered,
    stallMonitor,
    interactionMonitor,
    get serializations() {
      return serializations;
    },
    get maxInFlight() {
      return maxInFlight;
    },
    get inFlight() {
      return inFlight;
    },
    reply(fn: typeof response) {
      response = fn;
    },
    afterSerialize(fn: () => void) {
      afterSerialize = fn;
    },
    setAdmitted(value: boolean) {
      admitted = value;
    },
    setStallBusy(value: boolean) {
      stallBusy = value;
    },
    setOnline(value: boolean) {
      online = value;
      page.dispatchEvent(new Event(value ? "online" : "offline"));
    },
    setVisible(value: boolean) {
      visibility = value ? "visible" : "hidden";
      document.dispatchEvent(new Event("visibilitychange"));
    },
    pageEvent(name: string) {
      page.dispatchEvent(new Event(name));
    },
    offerStall(context?: StallContext) {
      stall?.record(clock.now, 550, context);
    },
    offer(operation: PerformanceOperation = "ui.response") {
      const handle = interactionMonitor.begin(operation, "desktop");
      if (!handle) return;
      if (operation === "ui.response")
        interactionMonitor.attributeUiResponse?.(handle, { kind: "overlay", trigger: "key" });
      interactionMonitor.end(handle, "completed", 75);
    },
    async close() {
      stall?.stop();
      interaction?.stop();
      uninstall();
      setUiTelemetryBusy("ime", false);
      setUiTelemetryBusy("scroll", false);
      await clock.settle();
      clock.close();
      assert.deepEqual(errors, [], "wire fixture errors");
    },
  };
}
