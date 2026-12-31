import type { Placement } from "./layoutJumps";
import type { ContinuitySignal } from "./reporter";
import { type ContinuityPorts, startUiContinuity } from "./install";

export const VIEWPORT = { width: 1200, height: 800 };
export type Rect = Omit<Placement, "ratio" | "viewport">;
/** The properties that make a browser lay out before it can answer. */
const GEOMETRY = [
  "getBoundingClientRect",
  "getClientRects",
  "offsetTop",
  "offsetLeft",
  "offsetWidth",
  "offsetHeight",
  "clientWidth",
  "clientHeight",
  "scrollTop",
  "scrollHeight",
  "innerText",
];

interface FakeElement {
  isConnected: boolean;
  firstElementChild: FakeElement | null;
  rect: Rect;
  paint: boolean;
  ownerDocument: unknown;
  querySelector(selector: string): unknown;
}

/** Elements that count every geometry read. */
function fakeElements(counts: { geometry: number }) {
  return (rect: Rect = { top: 0, left: 0, bottom: 0, right: 0 }): FakeElement => {
    const made: FakeElement = {
      isConnected: true,
      firstElementChild: null,
      rect,
      paint: true,
      ownerDocument: { createTreeWalker: () => ({ nextNode: () => null }) },
      querySelector: () => (made.paint ? {} : null),
    };
    for (const name of GEOMETRY)
      Object.defineProperty(made, name, {
        get() {
          counts.geometry += 1;
          return () => made.rect;
        },
      });
    return made;
  };
}

/** A page with a clock, a layout and an IntersectionObserver of its own. */
export function continuityPage() {
  let now = 0;
  let serial = 0;
  const tasks = new Map<number, { at: number; run: () => void }>();
  const frames = new Map<number, () => void>();
  const watchers = new Set<{
    target: FakeElement;
    margin: string;
    check: () => void;
  }>();
  const counts = { geometry: 0, timers: 0, observers: 0, lookups: 0 };
  const signals: { signal: ContinuitySignal; fields: Record<string, unknown> }[] = [];

  const element = fakeElements(counts);
  const found = new Map<string, FakeElement>();
  const document = Object.assign(new EventTarget(), {
    visibilityState: "visible",
    getElementById: (id: string) => found.get(`#${id}`) ?? null,
    querySelector(selector: string) {
      counts.lookups += 1;
      for (const [name, value] of found) if (selector.includes(name)) return value;
      return null;
    },
  });
  const visualViewport = new EventTarget();
  const window = Object.assign(new EventTarget(), { visualViewport });
  const root = element();
  found.set("#root", root);

  /** Same rule as the browser: the first look, then every crossing of "whole
   * target inside the frame". */
  const observe: ContinuityPorts["observe"] = (target, margin, deliver) => {
    counts.observers += 1;
    const node = target as unknown as FakeElement;
    const inset = margin.split(" ").map(Number.parseFloat);
    const [top, right, bottom, left] = [0, 1, 2, 3].map((side) => inset[side] ?? inset[0]!) as [
      number,
      number,
      number,
      number,
    ];
    let whole: boolean | undefined;
    const check = (): void => {
      const { rect } = node;
      const fits =
        node.isConnected &&
        rect.top >= -top &&
        rect.left >= -left &&
        rect.bottom <= VIEWPORT.height + bottom &&
        rect.right <= VIEWPORT.width + right;
      if (fits === whole) return;
      whole = fits;
      deliver({ ...rect, ratio: fits ? 1 : 0.5, viewport: VIEWPORT });
    };
    const watcher = { target: node, margin, check };
    watchers.add(watcher);
    return () => void watchers.delete(watcher);
  };

  /** One rendered frame: animation callbacks, then intersection results. */
  const render = (): void => {
    const pending = [...frames.values()];
    frames.clear();
    for (const run of pending) run();
    for (const watcher of Array.from(watchers)) if (watchers.has(watcher)) watcher.check();
  };
  const ports: ContinuityPorts = {
    document: document as unknown as Document,
    window: window as unknown as Window,
    timing: {
      now: () => now,
      after(ms, run) {
        counts.timers += 1;
        const id = ++serial;
        tasks.set(id, { at: now + ms, run });
        return () => void tasks.delete(id);
      },
      frame(run) {
        frames.set(++serial, run);
        return serial;
      },
      cancelFrame: (id) => void frames.delete(id),
      settled: (run) => queueMicrotask(run),
    },
    observe,
    emit: (signal, fields) => void signals.push({ signal, fields }),
  };

  return {
    ports,
    signals,
    counts,
    root,
    document,
    window,
    visualViewport,
    element,
    render,
    start: () => startUiContinuity(ports),
    pending: () => tasks.size,
    frames: () => frames.size,
    watching: () => watchers.size,
    show(selector: string, value: FakeElement | null) {
      if (value) found.set(selector, value);
      else found.delete(selector);
    },
    move(node: FakeElement, by: Partial<Record<"x" | "y", number>>) {
      const { x = 0, y = 0 } = by;
      const { top, left, bottom, right } = node.rect;
      node.rect = { top: top + y, bottom: bottom + y, left: left + x, right: right + x };
    },
    fire(target: EventTarget, type: string, extra: object = {}) {
      target.dispatchEvent(Object.assign(new Event(type), extra));
    },
    /** A long task: time passes, nothing is painted. */
    block(ms: number) {
      now += ms;
    },
    /** Let time pass at 60 Hz, one frame every 16 ms. */
    async run(ms: number) {
      // As in a browser, microtasks end before the next frame starts.
      await Promise.resolve();
      const end = now + ms;
      while (now < end) {
        now = Math.min(end, now + 16);
        for (const [id, task] of Array.from(tasks)) if (task.at <= now && tasks.delete(id)) task.run();
        render();
        await Promise.resolve();
      }
    },
    clearSignals: () => void signals.splice(0),
  };
}
export type ContinuityPage = ReturnType<typeof continuityPage>;

/** Desktop at rest: sidebar, one pane with its header, the Prompt. */
export function workspace(page: ContinuityPage) {
  const list = page.element({ top: 40, left: 0, bottom: 700, right: 240 });
  const rows = [0, 1, 2].map((index) =>
    page.element({ top: 40 + index * 30, left: 0, bottom: 70 + index * 30, right: 240 }),
  );
  list.firstElementChild = rows[0]!;
  const header = page.element({ top: 32, left: 640, bottom: 64, right: 1200 });
  const composer = page.element({ top: 300, left: 241, bottom: 770, right: 639 });
  page.show("sessions.list", list);
  page.show("data-cockpit-pane-header", header);
  page.show("data-composer-stack-slot", composer);
  return { list, rows, header, composer };
}
