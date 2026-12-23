import { spyOn, test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { createFreezeAnchor } from "../transcriptScrollAnchor";
import { transcriptScrollTracker } from "../transcriptScrollTelemetry";
import {
  TRANSCRIPT_VIEWPORT_RESTORE_MAX_DURATION_MS,
  TRANSCRIPT_VIEWPORT_RESTORE_WATCHDOG_MS,
} from "../transcriptViewport";
import { getTranscriptViewport, type TranscriptViewport } from "../transcriptViewportStore";
import { commitTimelineLayout, startViewportRestoreLoop } from "./useTranscriptAnchorEffects";
import type { TranscriptSharedRefs } from "./useTranscriptSharedRefs";

function fixture(anchorKey = "20", reachedStart = true, scrollOffset = -600) {
  const ref = <T>(current: T) => ({ current });
  const noop = () => undefined;
  let now = 0;
  let masked = true;
  let requests = 0;
  let boundaryRequests = 0;
  let nextFrame = 0;
  let mounted = true;
  const frames = new Map<number, FrameRequestCallback>();
  const timers = new Map<number, () => void>();
  const original = {
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
    CSS: globalThis.CSS,
  };
  Object.assign(globalThis, {
    requestAnimationFrame: (fn: FrameRequestCallback) => {
      frames.set(++nextFrame, fn);
      return nextFrame;
    },
    cancelAnimationFrame: (id: number) => frames.delete(id),
    CSS: { escape: (key: string) => key },
  });
  const clock = spyOn(performance, "now").mockImplementation(() => now);
  const timeout = spyOn(globalThis, "setTimeout").mockImplementation((fn, delay) => {
    assertEquals(delay, TRANSCRIPT_VIEWPORT_RESTORE_WATCHDOG_MS);
    timers.set(1, fn as () => void);
    return 1 as unknown as ReturnType<typeof setTimeout>;
  });
  const clear = spyOn(globalThis, "clearTimeout").mockImplementation((id) => {
    timers.delete(Number(id));
  });
  const rect = { top: 0, bottom: 500, left: 0, width: 500, height: 500 };
  const row = {
    getAttribute: (attr: string) => (attr === "data-key" ? "42" : null),
    getBoundingClientRect: () => ({ top: -450 - el.scrollTop, bottom: -250 - el.scrollTop }),
    closest: () => row,
  };
  const el = {
    scrollTop: -100,
    scrollHeight: 2000,
    clientHeight: 500,
    getBoundingClientRect: () => rect,
    querySelector: (selector: string) => (mounted && selector === '[data-key="42"]' ? row : null),
    contains: (node: unknown) => node === row,
    ownerDocument: { defaultView: null, elementFromPoint: () => row },
  } as unknown as HTMLDivElement;
  const paging = ref({ beforeSeq: 30, reachedStart, loadingOlder: false });
  const refs = {
    parentRef: ref(el),
    stick: ref(false),
    freezeRef: ref(createFreezeAnchor()),
    viewportRestoreActiveRef: ref(true),
    cancelViewportRestoreRef: ref(noop),
    setMaskingViewportRestore: (value: boolean) => {
      masked = value;
    },
    setFollowingLive: noop,
    scrollbackBoundaryRef: ref({ requested: false }),
    pagingRef: paging,
    requestOlderPageRef: ref((seek: boolean) => {
      assertEquals(seek, true);
      requests += 1;
      paging.current.loadingOlder = true;
    }),
    requestVisibleScrollbackBoundaryRef: ref(() => {
      boundaryRequests += 1;
    }),
  } as unknown as TranscriptSharedRefs;
  const saved: TranscriptViewport = {
    sessionId: "restore-regression",
    mode: "history",
    pageId: null,
    scrollOffset,
    anchorKey,
    anchorOffset: 120,
    following: false,
    touchedAt: 0,
  };
  const hydrationRef = ref({
    loading: false,
    itemsCount: 37,
    oldestLoadedSeq: 30,
    backfillingViewport: false,
  });
  const telemetry = spyOn(transcriptScrollTracker(el), "onViewportRestore").mockImplementation(
    noop,
  );
  const cleanup = startViewportRestoreLoop({
    sessionId: saved.sessionId,
    mode: saved.mode,
    saved,
    canRestore: true,
    restoreOffset: true,
    refs,
    hydrationRef,
    scrollbackFillRunRef: ref(0),
    scrollbackFillActiveRef: ref(false),
    setScrollbackLoading: noop,
  });
  return {
    el,
    refs,
    paging,
    hydrationRef,
    telemetry,
    saved,
    mountAnchor: (value: boolean) => {
      mounted = value;
    },
    frame(ms = 16) {
      now += ms;
      const pending = [...frames.values()];
      frames.clear();
      for (const fn of pending) fn(now);
    },
    expire() {
      now = TRANSCRIPT_VIEWPORT_RESTORE_WATCHDOG_MS;
      timers.get(1)?.();
    },
    requests: () => requests,
    masked: () => masked,
    boundaryRequests: () => boundaryRequests,
    pending: () => frames.size + timers.size,
    close() {
      cleanup();
      clock.mockRestore();
      timeout.mockRestore();
      clear.mockRestore();
      telemetry.mockRestore();
      Object.assign(globalThis, original);
    },
  };
}

test("[PERF-CI-12] hydrated missing anchor settles at a clamped detached offset and saves a fresh row", () => {
  for (const [key, reachedStart] of [
    ["20", true],
    ["35", false],
  ] as const) {
    const f = fixture(key, reachedStart, -3000);
    try {
      for (let i = 0; i < 4; i++) f.frame();
      assertEquals(f.masked(), false);
      assertEquals(f.refs.viewportRestoreActiveRef.current, false);
      assertEquals(f.el.scrollTop, -1500);
      assertEquals(f.requests(), 0);
      assertEquals(f.refs.freezeRef.current.key, "42");
      assertEquals(getTranscriptViewport(f.saved.sessionId, "history")?.anchorKey, "42");
      assertEquals(getTranscriptViewport(f.saved.sessionId, "history")?.following, false);
      assertEquals(f.telemetry.mock.calls[0]?.[1].timedOut, false);
      assertEquals(f.telemetry.mock.calls[0]?.[1].offsetFallback, true);
      assertEquals(f.pending(), 0);
      assertEquals(f.boundaryRequests(), 1);
    } finally {
      f.close();
    }
  }
});

test("[PERF-CI-12] older anchor seeks at most one page per cursor and two pages total", () => {
  const f = fixture("1", false);
  try {
    f.frame();
    f.frame();
    assertEquals(f.requests(), 1);
    f.paging.current = { beforeSeq: 25, loadingOlder: false, reachedStart: false };
    f.hydrationRef.current.oldestLoadedSeq = 25;
    f.frame();
    assertEquals(f.requests(), 2);
    f.paging.current = { beforeSeq: 22, loadingOlder: false, reachedStart: false };
    f.hydrationRef.current.oldestLoadedSeq = 22;
    f.frame();
    assertEquals(f.masked(), false);
    assertEquals(f.el.scrollTop, -600);
    assertEquals(f.pending(), 0);
  } finally {
    f.close();
  }
});

test("[PERF-CI-12] slow seek reveals settled offset at wall clock budget even with active loader", () => {
  const f = fixture("1", false);
  try {
    for (let i = 0; i < 4; i++) f.frame();
    assertEquals(f.masked(), true);
    f.frame(TRANSCRIPT_VIEWPORT_RESTORE_MAX_DURATION_MS);
    assertEquals(f.masked(), false);
    assertEquals(f.el.scrollTop, -600);
    assertEquals(f.telemetry.mock.calls[0]?.[1].timedOut, false);
    assertEquals(f.requests(), 1);
  } finally {
    f.close();
  }
});

test("[PERF-CI-12] a late geometry change at the soft deadline keeps a reachable detached position", () => {
  for (const [key, offset, expected] of [
    ["1", 0, 0],
    ["1", -600, -600],
    ["42", -600, -570],
  ] as const) {
    const f = fixture(key, false, offset);
    try {
      f.frame();
      // A history page has just changed the extent, or a busy main thread
      // did not provide three quiet frames before the soft deadline.
      Object.defineProperty(f.el, "scrollHeight", { value: 2200 });
      f.frame(TRANSCRIPT_VIEWPORT_RESTORE_MAX_DURATION_MS);
      assertEquals(f.masked(), false);
      assertEquals(f.refs.viewportRestoreActiveRef.current, false);
      assertEquals(f.refs.stick.current, false);
      assertEquals(f.el.scrollTop, expected);
      assertEquals(f.telemetry.mock.calls[0]?.[1].timedOut, false);
      assertEquals(f.telemetry.mock.calls[0]?.[1].offsetFallback, key !== "42");
      assertEquals(f.pending(), 0);
      assertEquals(f.boundaryRequests(), 1);
    } finally {
      f.close();
    }
  }
});

test("[PERF-CI-12] watchdog reveals transcript with no animation frames and reports once", () => {
  const f = fixture();
  try {
    f.expire();
    assertEquals(f.masked(), false);
    assertEquals(f.refs.viewportRestoreActiveRef.current, false);
    assertEquals(f.telemetry.mock.calls[0]?.[1].timedOut, true);
    assertEquals(f.pending(), 0);
    f.expire();
    assertEquals(f.telemetry.mock.calls.length, 1);
  } finally {
    f.close();
  }
});

test("user cancellation clears both clocks without timeout telemetry", () => {
  const f = fixture();
  try {
    f.frame();
    f.refs.cancelViewportRestoreRef.current();
    f.refs.viewportRestoreActiveRef.current = false;
    f.refs.setMaskingViewportRestore(false);
    assertEquals(f.pending(), 0);
    f.expire();
    f.frame();
    assertEquals(f.masked(), false);
    assertEquals(f.telemetry.mock.calls.length, 0);
    assertEquals(f.el.scrollTop, -600);
  } finally {
    f.close();
  }
});

test("a page that mounts the saved anchor converges to the anchor instead of falling back", () => {
  const f = fixture("42", false);
  try {
    // Hide the saved row until the older page commits.
    f.mountAnchor(false);
    f.hydrationRef.current.oldestLoadedSeq = 50;
    f.frame();
    assertEquals(f.requests(), 1);
    f.mountAnchor(true);
    f.paging.current = { beforeSeq: 30, loadingOlder: false, reachedStart: false };
    f.hydrationRef.current.oldestLoadedSeq = 30;
    for (let i = 0; i < 4; i++) f.frame();
    assertEquals(f.masked(), false);
    assertEquals(f.el.scrollTop, -570);
    assertEquals(f.telemetry.mock.calls[0]?.[1].anchorFound, true);
    assertEquals(f.telemetry.mock.calls[0]?.[1].offsetFallback, false);
  } finally {
    f.close();
  }
});

test("[PERF-CI-12] watchdog preserves settled geometry if the frame clock stalls during seek", () => {
  const f = fixture("1", false);
  try {
    for (let i = 0; i < 4; i++) f.frame();
    assertEquals(f.masked(), true);
    f.expire();
    assertEquals(f.masked(), false);
    assertEquals(f.el.scrollTop, -600);
    assertEquals(f.telemetry.mock.calls[0]?.[1].timedOut, false);
    assertEquals(f.refs.freezeRef.current.key, "42");
  } finally {
    f.close();
  }
});

test("cached mounted anchor settles even while the bootstrap loader refreshes", () => {
  const f = fixture("42", false);
  try {
    f.hydrationRef.current.loading = true;
    for (let i = 0; i < 4; i++) f.frame();
    assertEquals(f.masked(), false);
    assertEquals(f.el.scrollTop, -570);
    assertEquals(f.telemetry.mock.calls[0]?.[1].timedOut, false);
  } finally {
    f.close();
  }
});

test("[PERF-CI-12] a held anchor reveals the transcript while off-screen rows are still mounting", () => {
  const f = fixture("42", false);
  const scroller = f.el as unknown as { scrollHeight: number };
  try {
    let frames = 0;
    while (f.masked() && frames < 40) {
      // Retained history fills a few rows per frame, beyond the anchor.
      scroller.scrollHeight += 400;
      f.frame();
      frames += 1;
    }
    assertEquals(frames, 4);
    assertEquals(f.el.scrollTop, -570);
    assertEquals(f.telemetry.mock.calls[0]?.[1].timedOut, false);
  } finally {
    f.close();
  }
});

test("[PERF-CI-12] rows that still move the anchor keep the transcript masked until it holds", () => {
  const f = fixture("42", false);
  const scroller = f.el as unknown as { scrollHeight: number };
  try {
    for (let i = 0; i < 6; i++) {
      scroller.scrollHeight += 400;
      f.el.scrollTop -= 40;
      f.frame();
      assertEquals(f.masked(), true);
    }
    for (let i = 0; i < 3; i++) f.frame();
    assertEquals(f.masked(), false);
    assertEquals(f.el.scrollTop, -570);
  } finally {
    f.close();
  }
});

test("a failed seek cursor is not requested again within the same restore", () => {
  const f = fixture("1", false);
  try {
    f.frame();
    f.paging.current.loadingOlder = false;
    for (let i = 0; i < 3; i++) f.frame();
    assertEquals(f.requests(), 1);
    assertEquals(f.masked(), false);
  } finally {
    f.close();
  }
});

test("[PERF-CI-10] desktop live append defers geometry, but detached history prepend recovers synchronously once", () => {
  const ref = <T>(current: T) => ({ current });
  let heightReads = 0;
  let clientReads = 0;
  let top = 0;
  let height = 2000;
  const el = {
    get scrollTop() {
      return top;
    },
    set scrollTop(value: number) {
      top = value;
    },
    get scrollHeight() {
      heightReads++;
      return height;
    },
    get clientHeight() {
      clientReads++;
      return 500;
    },
  } as HTMLDivElement;
  const refs = {
    parentRef: ref(el),
    stick: ref(true),
    freezeRef: ref(createFreezeAnchor()),
    viewportRestoreActiveRef: ref(false),
    nativeScrollActiveRef: ref(false),
    prependJumpGuardRef: ref(null),
    lastLayoutGeometryRef: ref({ scrollTop: 0, scrollHeight: 1800, clientHeight: 500 }),
    reportScrollableRef: ref(() => {}),
  } as unknown as TranscriptSharedRefs;
  const row = { session_id: "s", seq: 3, kind: "turn_end" as const, stop_reason: "end_turn" };
  const ctx = {
    sessionId: "s",
    mode: "history" as const,
    working: true,
    windowLive: true,
    itemsCount: 2,
  };
  let runFrame: FrameRequestCallback | undefined;
  const originalRaf = globalThis.requestAnimationFrame;
  globalThis.requestAnimationFrame = (callback) => {
    runFrame = callback;
    return 1;
  };
  try {
    const appended = [row, { ...row, seq: 4 }];
    commitTimelineLayout(refs, { sessionId: "s", timeline: [row] }, appended, ctx, true);
    assertEquals([heightReads, clientReads], [0, 0]);
    runFrame?.(0);
    assertEquals([heightReads, clientReads], [1, 1]);
    assertEquals(refs.lastLayoutGeometryRef.current?.scrollHeight, 2000);

    // A native gesture owns detached scrolling, so no independent anchor
    // restore runs. The prepend guard must correct the full added extent.
    refs.stick.current = false;
    refs.nativeScrollActiveRef.current = true;
    refs.lastLayoutGeometryRef.current = { scrollTop: -400, scrollHeight: 2000, clientHeight: 500 };
    height = 2800;
    top = -1200;
    commitTimelineLayout(
      refs,
      { sessionId: "s", timeline: appended },
      [{ ...row, seq: 2 }, ...appended],
      ctx,
      true,
    );
    assertEquals(top, -400);
    assertEquals([heightReads, clientReads], [2, 2]);
    assertEquals(refs.lastLayoutGeometryRef.current?.scrollTop, -400);
  } finally {
    globalThis.requestAnimationFrame = originalRaf;
  }
});
