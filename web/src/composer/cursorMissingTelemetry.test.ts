import { test } from "bun:test";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { assert, assertEquals } from "../../../tools/test-assert";
import {
  COMPOSITION_QUIET_MS,
  CursorMonitor,
  cursorMissing,
  CursorMissingRate,
  TRANSITION_SETTLE_MS,
  type CursorObservation,
} from "./cursorMissingTelemetry";

const emptyNormal: CursorObservation = {
  owner: "sink",
  mode: "normal",
  nativeCaret: false,
  nativeSelection: false,
  vimPiece: true,
  nativeClass: false,
  focusedClass: false,
  empty: true,
};

test("the sink needs a visible Vim piece, not CM6's editable focus class", () => {
  assertEquals(cursorMissing(emptyNormal), false);
  assertEquals(cursorMissing({ ...emptyNormal, nativeClass: true, vimPiece: false }), true);
  assertEquals(cursorMissing({ ...emptyNormal, vimPiece: false }), true);
});

test("Insert and Vim-off can have a native caret or a native selection with no Vim piece", () => {
  for (const mode of ["insert", "off"] as const) {
    const content: CursorObservation = {
      ...emptyNormal,
      owner: "content",
      mode,
      vimPiece: false,
      nativeClass: mode === "insert",
      focusedClass: true,
    };
    assertEquals(cursorMissing(content), true);
    assertEquals(cursorMissing({ ...content, nativeCaret: true }), false);
    assertEquals(cursorMissing({ ...content, nativeSelection: true }), false);
  }
});

test("cursor incidents are bounded even when focus moves between editor lifetimes", () => {
  const rate = new CursorMissingRate();
  assertEquals(rate.canAdmit(0), true);
  assertEquals(rate.admit(0), true);
  assertEquals(rate.canAdmit(300), false);
  assertEquals(rate.admit(300), false);
  assertEquals(rate.admit(59_999), false);
  assertEquals(rate.canAdmit(60_000), true);
  assertEquals(rate.admit(60_000), true);
});

test("[PERF-CI] active IME typing bursts perform zero cursor geometry reads until settled", () => {
  assert(
    COMPOSITION_QUIET_MS > TRANSITION_SETTLE_MS,
    "composition quiet delay must exceed immediate transition settle delay",
  );
  const origRaf = globalThis.requestAnimationFrame;
  const origCancelRaf = globalThis.cancelAnimationFrame;
  const origSetTimeout = globalThis.setTimeout;
  const origClearTimeout = globalThis.clearTimeout;
  const origGetComputedStyle = globalThis.getComputedStyle;
  const origMutationObserver = globalThis.MutationObserver;
  const origElement = globalThis.Element;

  let nextId = 1;
  const rafs = new Map<number, FrameRequestCallback>();
  const timers = new Map<number, { fn: () => void; delay: number }>();
  let styleReads = 0;

  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    const id = nextId++;
    rafs.set(id, cb);
    return id;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = ((id: number) => {
    rafs.delete(id);
  }) as typeof cancelAnimationFrame;
  globalThis.setTimeout = ((fn: () => void, delay?: number) => {
    const id = nextId++;
    timers.set(id, { fn, delay: Number(delay ?? 0) });
    return id as unknown as ReturnType<typeof setTimeout>;
  }) as unknown as typeof setTimeout;
  globalThis.clearTimeout = ((id: ReturnType<typeof setTimeout>) => {
    timers.delete(id as unknown as number);
  }) as unknown as typeof clearTimeout;
  globalThis.getComputedStyle = (() => {
    styleReads += 1;
    return {
      caretColor: "rgb(0, 0, 0)",
      visibility: "visible",
      display: "block",
      opacity: "1",
    } as CSSStyleDeclaration;
  }) as unknown as typeof getComputedStyle;
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() {}
    takeRecords() {
      return [];
    }
  } as unknown as typeof MutationObserver;
  globalThis.Element = class {} as unknown as typeof Element;

  const flushRafs = () => {
    const batch = [...rafs.entries()];
    rafs.clear();
    for (const [, cb] of batch) cb(performance.now());
  };

  const contentDOM = new EventTarget() as EventTarget & {
    contains: (node: unknown) => boolean;
  };
  const anchorEl = {
    closest: () => null,
  };
  const anchorNode = { parentElement: anchorEl };
  contentDOM.contains = (node: unknown) => node === anchorNode;

  const win = new EventTarget();
  const doc = Object.assign(new EventTarget(), {
    activeElement: contentDOM,
    hidden: false,
    documentElement: { getAttribute: () => null },
    defaultView: win,
    hasFocus: () => true,
    getSelection: () => ({
      rangeCount: 1,
      anchorNode,
      focusNode: anchorNode,
      isCollapsed: true,
      getRangeAt: () => ({
        getBoundingClientRect: () => ({ width: 1, height: 18, top: 0, bottom: 18 }),
      }),
    }),
  });

  const view = {
    dom: {
      ownerDocument: doc,
      isConnected: true,
      contains: () => false,
      closest: () => null,
      querySelector: () => null,
      classList: { contains: () => true },
    },
    contentDOM,
    compositionStarted: false,
    state: EditorState.create({ doc: "hello", extensions: [EditorView.editable.of(true)] }),
  } as unknown as EditorView;

  const monitor = new CursorMonitor(view, "sess-test");
  try {
    // Discard mount schedule.
    rafs.clear();
    timers.clear();
    styleReads = 0;

    // Simulate 5 Chinese IME phrase commits interspersed with renewed composition.
    for (let i = 0; i < 5; i++) {
      contentDOM.dispatchEvent(new Event("compositionend"));
      flushRafs();
      assertEquals(timers.size, 1);
      assertEquals([...timers.values()][0]!.delay, COMPOSITION_QUIET_MS);
      assertEquals(styleReads, 0);
      contentDOM.dispatchEvent(new Event("compositionstart"));
      assertEquals(timers.size, 0);
      assertEquals(styleReads, 0);
    }

    // One final compositionend followed by beforeinput defers again without reading styles.
    contentDOM.dispatchEvent(new Event("compositionend"));
    flushRafs();
    assertEquals(timers.size, 1);
    contentDOM.dispatchEvent(new Event("beforeinput"));
    assertEquals(timers.size, 0);
    flushRafs();
    assertEquals(timers.size, 1);
    assertEquals(styleReads, 0);

    // Once quiet period finishes, one inspection runs and reads styles.
    const settled = [...timers.values()][0]!;
    timers.clear();
    settled.fn();
    assert(styleReads >= 1, `expected settled inspection to read computed style, got ${styleReads}`);
  } finally {
    monitor.destroy();
    globalThis.requestAnimationFrame = origRaf;
    globalThis.cancelAnimationFrame = origCancelRaf;
    globalThis.setTimeout = origSetTimeout;
    globalThis.clearTimeout = origClearTimeout;
    globalThis.getComputedStyle = origGetComputedStyle;
    globalThis.MutationObserver = origMutationObserver;
    globalThis.Element = origElement;
  }
});
