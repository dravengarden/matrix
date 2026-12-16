import { test } from "bun:test";
import { readFileSync } from "node:fs";
import { assertEquals, assertMatch } from "../../../tools/test-assert.ts";
import { observeBox, syncFrameSize } from "./TranscriptMarkdown";

test("frame sizing measures committed layout synchronously and skips unchanged or hidden boxes", () => {
  const values = new Map<string, string>();
  const writes: string[] = [];
  const outer = {
    style: {
      getPropertyValue: (key: string) => values.get(key) ?? "",
      setProperty(key: string, value: string) {
        values.set(key, value);
        writes.push(value);
      },
    },
  } as unknown as HTMLElement;
  const box = { offsetWidth: 200, offsetHeight: 100 };
  const inner = box as HTMLElement;
  syncFrameSize(outer, inner, true, 0.65);
  assertEquals(values.get("--matrix-transcript-frame-height"), "65px");
  assertEquals(values.get("--matrix-transcript-frame-width"), "130px");
  syncFrameSize(outer, inner, true, 0.65);
  box.offsetHeight = 120;
  syncFrameSize(outer, inner, true, 0.65);
  box.offsetHeight = 0;
  box.offsetWidth = 0;
  syncFrameSize(outer, inner, true, 0.65);
  assertEquals(writes, ["65px", "130px", "78px"]);
});

test("mount and text updates measure in a layout effect, independent of observer delivery", () => {
  const source = readFileSync(new URL("./TranscriptMarkdown.tsx", import.meta.url), "utf8");
  assertMatch(
    source,
    /useLayoutEffect\(\(\) => \{\s*const outer = frame.current;\s*const inner = content.current;\s*if \(transform && outer && inner\) syncFrameSize\(outer, inner, shrink, scale\);\s*\}, \[transform, shrink, scale, frame, content, text\]\)/,
  );
  assertMatch(
    source,
    /useScaledFrame\(activeTransform, shrink, scale, frame, content, markdown.text\)/,
  );
});

test("resize observers share one deferred frame and discard disconnected work", () => {
  const original = {
    ResizeObserver: globalThis.ResizeObserver,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
  };
  const notifications: ResizeObserverCallback[] = [];
  const frames = new Map<number, FrameRequestCallback>();
  let next = 0;
  const writes: number[] = [];
  try {
    globalThis.ResizeObserver = class {
      constructor(callback: ResizeObserverCallback) {
        notifications.push(callback);
      }
      observe() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
    globalThis.requestAnimationFrame = (callback) => {
      frames.set(++next, callback);
      return next;
    };
    globalThis.cancelAnimationFrame = (id) => {
      frames.delete(id);
    };
    const stopA = observeBox({} as HTMLElement, () => writes.push(1));
    const stopB = observeBox({} as HTMLElement, () => writes.push(2));
    const stopC = observeBox({} as HTMLElement, () => writes.push(3));
    for (const notify of notifications) {
      notify([{} as ResizeObserverEntry], {} as ResizeObserver);
      notify([{} as ResizeObserverEntry], {} as ResizeObserver);
    }
    stopC();
    assertEquals(writes, []);
    assertEquals(frames.size, 1);
    frames.get(1)!(0);
    assertEquals(writes, [1, 2]);
    stopA();
    stopB();
  } finally {
    Object.assign(globalThis, original);
  }
});

test("native frame does not activate transform measurement or reset inherited scale", () => {
  const source = readFileSync(new URL("./TranscriptMarkdown.tsx", import.meta.url), "utf8");
  assertMatch(source, /const transform = mode === "transform"/);
  assertMatch(source, /const activeTransform = context\?\.mode === "transform"/);
  assertMatch(source, /if \(context.mode === "native"\) return base;/);
  assertMatch(source, /const FRAME_NATIVE: CSSProperties = \{ display: "contents" \}/);
});
