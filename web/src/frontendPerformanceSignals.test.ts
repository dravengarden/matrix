import { afterEach, beforeEach, expect, test } from "bun:test";
import { startFrontendPerformanceSignals } from "./frontendPerformanceSignals";
import { createPerformanceMonitor } from "./services/performanceMonitor";
import { noteObservedStall } from "./stallContext";

class FixtureElement {
  lookups = 0;
  constructor(readonly prompt: boolean) {}
  closest() {
    this.lookups++;
    return this.prompt ? this : null;
  }
}

/** `isTrusted` cannot be forged on a real Event, so dispatch plain records. */
class FixtureDocument {
  visibilityState = "visible";
  private readonly listeners = new Map<string, Set<(event: unknown) => void>>();
  addEventListener(type: string, listener: (event: unknown) => void) {
    const listeners = this.listeners.get(type) ?? new Set();
    this.listeners.set(type, listeners.add(listener));
  }
  removeEventListener(type: string, listener: (event: unknown) => void) {
    this.listeners.get(type)?.delete(listener);
  }
  dispatch(type: string, event: unknown) {
    for (const listener of this.listeners.get(type) ?? []) listener(event);
  }
}

type Entry = Record<string, unknown>;
const saved: [string, PropertyDescriptor | undefined][] = [];
let document: FixtureDocument;
let deliver: (entries: Entry[]) => void;
let supported: string[];

beforeEach(() => {
  document = new FixtureDocument();
  supported = ["event", "longtask"];
  deliver = () => {};
  class FixtureObserver {
    static get supportedEntryTypes() {
      return supported;
    }
    constructor(private readonly callback: (list: { getEntries(): Entry[] }) => void) {}
    observe({ type }: { type: string }) {
      if (type === "event") deliver = (entries) => this.callback({ getEntries: () => entries });
    }
    disconnect() {
      deliver = () => {};
    }
  }
  for (const [key, value] of Object.entries({
    document,
    Element: FixtureElement,
    PerformanceObserver: FixtureObserver,
  })) {
    saved.push([key, Object.getOwnPropertyDescriptor(globalThis, key)]);
    Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
  }
  // Leave no stall from another test in the shared ring.
  for (let i = 0; i < 32; i++) noteObservedStall(0, 0);
});
afterEach(() => {
  for (const [key, descriptor] of saved.splice(0)) {
    if (descriptor) Object.defineProperty(globalThis, key, descriptor);
    else Reflect.deleteProperty(globalThis, key);
  }
});

const prompt = new FixtureElement(true);
function slowKey(startTime: number, delay: number, handlers: number, duration: number): Entry {
  const processingStart = startTime + delay;
  return {
    name: "keydown",
    target: prompt,
    startTime,
    processingStart,
    processingEnd: processingStart + handlers,
    duration,
  };
}
function press(target: FixtureElement, trusted = true) {
  document.dispatch("keydown", {
    target,
    isTrusted: trusted,
    timeStamp: performance.now() - 3,
  });
}
function rows(monitor: ReturnType<typeof createPerformanceMonitor>) {
  return Object.fromEntries(
    monitor
      .take("prompt.long_input", 24)
      .histograms.map(({ milestone, count, sum }) => [milestone, [count, Math.round(sum * 1000)]]),
  );
}

test("a slow keydown is split into delay, handlers and presentation, blocked or not", () => {
  const monitor = createPerformanceMonitor(undefined, { aggregated: true });
  const stop = startFrontendPerformanceSignals(monitor, "desktop", "blink", true);
  noteObservedStall(1010, 80);
  // The key's own long task starts just before its handler and is no cause.
  noteObservedStall(4059, 70);
  deliver([slowKey(1000, 100, 20, 152), slowKey(4000, 60, 65, 160)]);
  expect(rows(monitor)).toEqual({
    end: [2, 312],
    event_timing: [2, 312],
    input_delay: [2, 160],
    input_delay_blocked: [1, 100],
    input_delay_unblocked: [1, 60],
    handlers: [2, 85],
    presentation: [2, 67],
  });
  stop();
});

test("the delay is not classified without a stall observer, nor split without handler times", () => {
  supported = ["event"];
  const monitor = createPerformanceMonitor(undefined, { aggregated: true });
  const stop = startFrontendPerformanceSignals(monitor, "desktop", "webkit", true);
  deliver([
    slowKey(1000, 100, 20, 152),
    {
      name: "keydown",
      target: prompt,
      startTime: 9,
      processingStart: 0,
      processingEnd: 0,
      duration: 80,
    },
  ]);
  expect(rows(monitor)).toEqual({
    end: [2, 232],
    event_timing: [2, 232],
    input_delay: [1, 100],
    handlers: [1, 20],
    presentation: [1, 32],
  });
  stop();
});

test("a burst sharing one callback with other entries keeps every slow keydown", () => {
  const monitor = createPerformanceMonitor(undefined, { aggregated: true });
  const stop = startFrontendPerformanceSignals(monitor, "desktop", "blink", true);
  const other = { name: "pointermove", duration: 90 };
  deliver(Array.from({ length: 900 }, (_, i) => (i % 3 ? other : slowKey(i * 100, 50, 5, 64))));
  expect(monitor.coverage("prompt.long_input")).toMatchObject({ begun: 300, droppedBuffer: 0 });
  expect(rows(monitor).end).toEqual([300, 19_200]);
  stop();
});

test("every trusted Prompt keydown counts with one DOM lookup per target and no slow sample", () => {
  const monitor = createPerformanceMonitor(undefined, { aggregated: true });
  const stop = startFrontendPerformanceSignals(monitor, "desktop", "blink", true);
  const editor = new FixtureElement(true);
  const elsewhere = new FixtureElement(false);
  for (let i = 0; i < 250; i++) press(editor);
  for (let i = 0; i < 5; i++) press(elsewhere);
  press(editor, false);
  document.visibilityState = "hidden";
  press(editor);
  document.visibilityState = "visible";
  expect(editor.lookups).toBe(2);
  expect(elsewhere.lookups).toBe(1);
  expect(monitor.coverage("prompt.long_input")).toMatchObject({ begun: 0, ended: 0, pending: 0 });
  const [count] = rows(monitor).keydown!;
  expect(count).toBe(250);
  stop();
  press(editor);
  expect(monitor.pending).toBe(0);
});

test("an older Controller keeps receiving exactly the existing slow-input milestones", () => {
  const monitor = createPerformanceMonitor();
  const stop = startFrontendPerformanceSignals(monitor, "desktop", "blink", true);
  press(prompt);
  deliver([slowKey(1000, 100, 20, 152)]);
  expect(monitor.drain().samples.map(({ milestones }) => milestones)).toEqual([
    { event_timing: 152, input_delay: 100 },
  ]);
  stop();
});
