import { test } from "bun:test";
import { assertEquals } from "../../../../tools/test-assert.ts";
import { observeDockDensity } from "../../desktop/reader/DockOverflowPopover";
import { publishCoverHeight } from "../../desktop/reader/useReaderCover";
import { holdLeftEdge } from "./heldLeftEdge";

/** Elements whose geometry reads are counted, with observations and frames
 * delivered by hand: a read outside `observe()` is a forced layout. */
function harness() {
  const original = {
    ResizeObserver: globalThis.ResizeObserver,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
  };
  let deliver = () => {};
  let frame: (() => void) | undefined;
  let observing = false;
  let forced = 0;
  Object.assign(globalThis, {
    ResizeObserver: class {
      constructor(callback: () => void) {
        deliver = callback;
      }
      observe() {}
      disconnect() {
        deliver = () => {};
      }
    },
    requestAnimationFrame: (callback: () => void) => {
      frame = callback;
      return 1;
    },
    cancelAnimationFrame: () => {
      frame = undefined;
    },
  });
  const element = (size: { width: number; height: number }) => {
    const properties = new Map<string, string>();
    const read = (value: number) => {
      if (!observing) forced += 1;
      return value;
    };
    return {
      style: {
        translate: "",
        setProperty: (key: string, value: string) => properties.set(key, value),
        removeProperty: (key: string) => properties.delete(key),
      },
      properties,
      get offsetWidth() {
        return read(size.width);
      },
      get clientWidth() {
        return read(size.width);
      },
      get offsetHeight() {
        return read(size.height);
      },
    };
  };
  return {
    element,
    observe() {
      observing = true;
      deliver();
      observing = false;
    },
    frame() {
      const callback = frame;
      frame = undefined;
      callback?.();
    },
    forced: () => forced,
    restore: () => Object.assign(globalThis, original),
  };
}

test("[PERF-CI-13] holding the dock's left edge never forces a layout", () => {
  const h = harness();
  try {
    const size = { width: 200, height: 30 };
    const pane = { width: 800, height: 600 };
    const row = h.element(size);
    const stop = holdLeftEdge(
      row as unknown as HTMLElement,
      h.element(pane) as unknown as HTMLElement,
    );
    h.observe();
    assertEquals(row.style.translate, "");
    // An item joins: the left edge holds. A new pane width centers again.
    size.width = 260;
    h.observe();
    assertEquals(row.style.translate, "30px 0");
    pane.width = 700;
    h.observe();
    assertEquals(row.style.translate, "");
    stop();
    assertEquals(h.forced(), 0);
  } finally {
    h.restore();
  }
});

test("[PERF-CI-13] publishing a reader cover never forces a layout", () => {
  const h = harness();
  try {
    const size = { width: 400, height: 48 };
    const target = h.element({ width: 800, height: 600 });
    const stop = publishCoverHeight(
      h.element(size) as unknown as HTMLElement,
      target as unknown as HTMLElement,
      "--cover",
    );
    h.observe();
    size.height = 64;
    h.observe();
    assertEquals(target.properties.get("--cover"), undefined);
    h.frame();
    assertEquals(target.properties.get("--cover"), "64px");
    stop();
    assertEquals(target.properties.size, 0);
    assertEquals(h.forced(), 0);
  } finally {
    h.restore();
  }
});

test("[PERF-CI-13] measuring the dock's density never forces a layout", () => {
  const h = harness();
  try {
    const pane = { width: 800, height: 600 };
    const seen: [string, boolean][] = [];
    const stop = observeDockDensity(h.element(pane) as unknown as HTMLElement, (density, initial) =>
      seen.push([density, initial]),
    );
    assertEquals(seen, []);
    h.observe();
    pane.width = 200;
    h.observe();
    assertEquals(seen, [
      ["full", true],
      ["narrow", false],
    ]);
    stop();
    assertEquals(h.forced(), 0);
  } finally {
    h.restore();
  }
});
