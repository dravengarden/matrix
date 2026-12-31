import { spyOn, test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { clearTranscriptViewport, getTranscriptViewport } from "../transcriptViewportStore";
import { isUiTelemetryBusy } from "../uiTelemetry";
import { createScrollCoreHelpers, type ScrollMutableState } from "./transcriptScrollCore";
import { bindScrollInteractionReset, createInputScrollHandlers, createNavigationScrollHandlers, createOnScrollHandler } from "./transcriptScrollListeners";
import type { TranscriptSharedRefs } from "./useTranscriptSharedRefs";

test("dropped touch end watchdog releases render ownership and telemetry", () => {
  const ref = <T>(current: T) => ({ current });
  const noop = () => {};
  const refs = {
    stick: ref(true), freezeRef: ref({ key: null }),
    nativeScrollActiveRef: ref(false), viewportRestoreActiveRef: ref(false),
    sessionIdRef: ref("watchdog-test"), workingRef: ref(true),
    managesScrollHistoryRef: ref(true), renderPausedRef: ref(false),
    setRenderPausedForScroll: noop, setDrawerCatchupStep: noop,
    cancelHistoryRelease: noop,
  } as unknown as TranscriptSharedRefs;
  const state: ScrollMutableState = {
    touching: true, pointerScrolling: false, magneticArmed: false, magneticSettling: false, magneticCancelled: false,
    directManipulationCount: 0, directManipulationShouldFollow: false,
    nativeScrollSettleTimer: undefined, directManipWatchdogTimer: undefined,
    driftRepinRaf: 0, lastMousePoint: null,
  };
  const el = { scrollTop: 0, scrollHeight: 1000, clientHeight: 500 } as HTMLDivElement;
  const core = createScrollCoreHelpers(el, false, refs, state);
  let expire: (() => void) | undefined;
  const originalTimeout = globalThis.setTimeout;
  const timer = spyOn(globalThis, "setTimeout").mockImplementation((callback, delay, ...args) => {
    if (delay === 8_000) {
      expire = callback as () => void;
      return originalTimeout(() => {}, delay);
    }
    return originalTimeout(callback, delay, ...args);
  });
  const target = new EventTarget();
  const unbind = bindScrollInteractionReset(target, core.resetStuckInteraction);
  try {
    core.markNativeScrollActive("touch");
    assertEquals(refs.renderPausedRef.current, true);
    assertEquals(isUiTelemetryBusy(), true);
    assertEquals(typeof expire, "function");
    expire?.();
    assertEquals(state.touching, false);
    assertEquals(refs.nativeScrollActiveRef.current, false);
    assertEquals(refs.renderPausedRef.current, false);
    assertEquals(isUiTelemetryBusy(), false);
    state.touching = true;
    core.markNativeScrollActive("touch");
    target.dispatchEvent(new Event("blur"));
    assertEquals(state.touching, false);
    assertEquals(isUiTelemetryBusy(), false);
    assertEquals(refs.renderPausedRef.current, false);
  } finally {
    unbind();
    core.resetStuckInteraction();
    timer.mockRestore();
  }
});

function scrollFixture() {
  const ref = <T>(current: T) => ({ current });
  const noop = () => {};
  let focusedMessage = false;
  let requests = 0;
  let restoreCancels = 0;
  let masked = true;
  const writes: ScrollToOptions[] = [];
  const rect = { top: 0, left: 0, right: 500, bottom: 500, width: 500, height: 500 };
  const el = {
    scrollTop: -30, scrollHeight: 2000, clientHeight: 500, offsetWidth: 500, clientWidth: 500,
    closest: () => null,
    querySelector: (selector: string) => focusedMessage && selector === "[data-reader-focused-message]" ? {} : null,
    querySelectorAll: () => [],
    getBoundingClientRect: () => rect,
    ownerDocument: { defaultView: null, elementFromPoint: () => null },
    scrollTo: (options: ScrollToOptions) => writes.push(options),
  } as unknown as HTMLDivElement;
  const refs = {
    parentRef: ref(el), stick: ref(false), freezeRef: ref({ key: null, self: false }),
    historyPrependDeferredRef: ref(false), prependJumpGuardRef: ref(null), lastLayoutGeometryRef: ref(null),
    nativeScrollActiveRef: ref(false), viewportRestoreActiveRef: ref(false),
    cancelViewportRestoreRef: ref(() => { restoreCancels += 1; }),
    setMaskingViewportRestore: (value: boolean) => { masked = value; },
    sessionIdRef: ref("magnetic-test"), workingRef: ref(true),
    managesScrollHistoryRef: ref(true), renderPausedRef: ref(false),
    setRenderPausedForScroll: noop, setDrawerCatchupStep: noop, setFollowingLive: noop,
    cancelHistoryRelease: noop, scheduleHistoryRelease: noop,
    expandRecycledRowsRef: ref(noop), reportScrollableRef: ref(noop),
    magneticHapticsRef: ref(false), historyPrefetchArmedRef: ref(true),
    startDrawerCatchupRef: ref(noop), drawerCatchupActiveRef: ref(false), pagingRef: ref({ reachedStart: false, beforeSeq: 20 }),
    requestOlderPageRef: ref(() => { requests += 1; }),
    scrollbackRetryCountRef: ref(0),
  } as unknown as TranscriptSharedRefs;
  const state: ScrollMutableState = {
    touching: false, pointerScrolling: false, magneticArmed: false, magneticSettling: false, magneticCancelled: false,
    directManipulationCount: 0, directManipulationShouldFollow: false,
    nativeScrollSettleTimer: undefined, directManipWatchdogTimer: undefined,
    driftRepinRaf: 0, lastMousePoint: null,
  };
  const core = createScrollCoreHelpers(el, true, refs, state);
  const input = createInputScrollHandlers(el, refs, state, core);
  const onScroll = createOnScrollHandler(el, refs, state, core);
  return { el, refs, state, core, input, onScroll, writes, requests: () => requests,
    restoreCancels: () => restoreCancels, masked: () => masked,
    focusMessage: () => { focusedMessage = true; } };
}

test("detached wheel input only requests the armed oldest-edge fallback", () => {
  const f = scrollFixture();
  const wheel = { deltaY: -120, deltaX: 0, target: null } as WheelEvent;
  try {
    f.input.onWheel(wheel);
    assertEquals(f.requests(), 0);
    f.el.scrollTop = -1500;
    f.input.onWheel(wheel);
    f.input.onWheel(wheel);
    assertEquals(f.requests(), 1);
    assertEquals(f.refs.historyPrefetchArmedRef.current, false);
  } finally {
    f.core.resetStuckInteraction();
  }
});

for (const gesture of ["wheel", "touch", "pointer"] as const) {
  test(`a trailing ${gesture} at the live edge keeps following after the smooth return`, () => {
    const f = scrollFixture();
    try {
      f.refs.stick.current = true;
      f.state.magneticSettling = true;
      f.el.scrollTop = 0;
      if (gesture === "wheel") f.input.onWheel({ deltaY: 1, deltaX: 0, target: null } as WheelEvent);
      if (gesture === "touch") f.input.onTouchStart();
      if (gesture === "pointer") f.input.onPointerDown({ pointerType: "mouse", button: 0, clientX: 20 } as PointerEvent);
      assertEquals(f.refs.stick.current, true);
    } finally {
      f.core.resetStuckInteraction();
    }
  });
}

test("switching sessions during wheel settle saves following without losing a deliberate pause", () => {
  for (const moving of [false, true]) {
    const f = scrollFixture();
    const id = f.refs.sessionIdRef.current;
    const nav = createNavigationScrollHandlers(f.el, f.refs, f.state, f.core);
    try {
      f.el.scrollTop = moving ? -2 : 0;
      if (moving) {
        f.core.markNativeScrollActive("wheel");
        f.onScroll();
      }
      nav.onSaveViewport();
      assertEquals(getTranscriptViewport(id, "history")?.following, moving);
    } finally {
      f.core.resetStuckInteraction();
      clearTranscriptViewport(id);
    }
  }
});

test("blur during the settle delay saves the same follow decision as a completed gesture", () => {
  for (const [offset, focused, expected] of [[-2, false, true], [-200, false, false], [-2, true, false]] as const) {
    const f = scrollFixture();
    const target = new EventTarget();
    const unbind = bindScrollInteractionReset(target, f.input.resetStuckInteraction);
    const id = f.refs.sessionIdRef.current;
    try {
      if (focused) f.focusMessage();
      f.el.scrollTop = offset;
      f.core.markNativeScrollActive("wheel");
      f.onScroll();
      target.dispatchEvent(new Event("blur"));
      assertEquals(f.refs.stick.current, expected);
      assertEquals(getTranscriptViewport(id, "history")?.following, expected);
      assertEquals(f.el.scrollTop, expected ? 0 : offset);
    } finally {
      unbind();
      f.core.resetStuckInteraction();
      clearTranscriptViewport(id);
    }
  }
});

test("magnetic smooth frames retain follow; genuine input cancels and cursor prevents settling", () => {
  const originalMatchMedia = globalThis.matchMedia;
  globalThis.matchMedia = (() => ({ matches: false })) as typeof matchMedia;
  const callbacks = new Map<number, () => void>();
  const originalTimeout = globalThis.setTimeout;
  const timer = spyOn(globalThis, "setTimeout").mockImplementation((callback, delay, ...args) => {
    if (delay === 240 || delay === 360) {
      callbacks.set(delay, callback as () => void);
      return originalTimeout(() => {}, delay);
    }
    return originalTimeout(callback, delay, ...args);
  });
  const f = scrollFixture();
  try {
    f.core.markNativeScrollActive("wheel");
    callbacks.get(240)!();
    assertEquals(f.state.magneticSettling, true);
    assertEquals(f.refs.stick.current, true);
    f.el.scrollTop = -15;
    f.onScroll();
    assertEquals(f.refs.stick.current, true);
    assertEquals(f.state.magneticSettling, true);
    f.input.onWheel({ deltaY: 10, deltaX: 0, target: null } as WheelEvent);
    assertEquals(f.state.magneticSettling, false);
    assertEquals(f.refs.stick.current, false);
    assertEquals(f.writes.at(-1), { top: -15, behavior: "instant" });
    callbacks.get(240)!();
    assertEquals(f.refs.stick.current, false);
    assertEquals(f.refs.nativeScrollActiveRef.current, false);

    for (const interrupt of [
      () => f.input.onTouchStart(),
      () => f.input.onPointerDown({ pointerType: "mouse", button: 0, clientX: 20 } as PointerEvent),
      () => f.input.onKeyDown({ key: "ArrowDown" } as KeyboardEvent),
    ]) {
      f.core.markNativeScrollActive("wheel");
      callbacks.get(240)!();
      assertEquals(f.state.magneticSettling, true);
      interrupt();
      assertEquals(f.state.magneticSettling, false);
      assertEquals(f.refs.stick.current, false);
      f.core.resetStuckInteraction();
    }

    // Once smooth scrolling has reached the edge, another small upward
    // gesture detaches normally and can settle back into following.
    f.core.markNativeScrollActive("wheel");
    callbacks.get(240)!();
    f.el.scrollTop = 0;
    f.input.onWheel({ deltaY: -2, deltaX: 0, target: null } as WheelEvent);
    f.el.scrollTop = -2;
    assertEquals(f.refs.stick.current, false);
    callbacks.get(240)!();
    assertEquals(f.refs.stick.current, true);
    f.core.detach("desktop_nav");
    f.core.resetStuckInteraction();

    const beforeFocusWrites = f.writes.length;
    f.focusMessage();
    f.core.markNativeScrollActive("wheel");
    callbacks.get(240)!();
    assertEquals(f.refs.stick.current, false);
    assertEquals(f.state.magneticSettling, false);
    assertEquals(f.writes.length, beforeFocusWrites);
  } finally {
    f.core.resetStuckInteraction();
    globalThis.matchMedia = originalMatchMedia;
    timer.mockRestore();
  }
});

test("reader wheel input cancels the viewport watchdog before unmasking", () => {
  const f = scrollFixture();
  try {
    f.refs.viewportRestoreActiveRef.current = true;
    f.input.onWheel({ deltaY: -120, deltaX: 0, target: null } as WheelEvent);
    assertEquals(f.restoreCancels(), 1);
    assertEquals(f.refs.viewportRestoreActiveRef.current, false);
    assertEquals(f.masked(), false);
  } finally {
    f.core.resetStuckInteraction();
  }
});

test("pager and drawer use cached geometry throughout nested horizontal gestures", () => {
  for (const following of [true, false]) {
    const f = scrollFixture();
    f.refs.stick.current = following;
    f.refs.lastLayoutGeometryRef.current = f.core.sGeom();
    if (!following) f.refs.freezeRef.current.key = "reading-row";
    let reads = 0;
    for (const key of ["scrollTop", "clientHeight", "scrollHeight"] as const) {
      const value = f.el[key];
      Object.defineProperty(f.el, key, { get: () => { reads++; return value; } });
    }
    const bounds = spyOn(f.el, "getBoundingClientRect");
    try {
      for (let i = 0; i < 4; i++) {
        f.input.onDirectManipulationStart();
        f.input.onDirectManipulationStart();
        f.onScroll();
        f.input.onDirectManipulationEnd();
        assertEquals(f.refs.nativeScrollActiveRef.current, true);
        f.input.onDirectManipulationEnd();
      }
      assertEquals(f.refs.nativeScrollActiveRef.current, false);
      assertEquals(f.refs.stick.current, following);
      const saved = getTranscriptViewport(f.refs.sessionIdRef.current, "history");
      assertEquals(saved?.scrollOffset, following ? 0 : -30);
      assertEquals(saved?.anchorKey, following ? null : "reading-row");
      assertEquals(reads, 0);
      assertEquals(bounds.mock.calls.length, 0);
    } finally {
      clearTranscriptViewport(f.refs.sessionIdRef.current);
      bounds.mockRestore();
      f.core.resetStuckInteraction();
    }
  }
});

test("interrupted momentum saves the offset and skips stale anchor work after navigation", () => {
  const f = scrollFixture();
  const originalFrame = globalThis.requestAnimationFrame;
  const frames: FrameRequestCallback[] = [];
  globalThis.requestAnimationFrame = (callback) => frames.push(callback);
  const capture = spyOn(f.core, "captureAnchor");
  const session = f.refs.sessionIdRef.current;
  try {
    f.refs.freezeRef.current.key = "old-row";
    f.core.checkpoint.remember(-47, true);
    f.input.onDirectManipulationStart();
    f.input.onDirectManipulationEnd();
    const saved = getTranscriptViewport(session, "history");
    assertEquals(saved?.scrollOffset, -47);
    assertEquals(saved?.anchorKey, null);
    assertEquals(capture.mock.calls.length, 0);
    f.refs.sessionIdRef.current = "another-session";
    assertEquals(frames.length, 1);
    frames[0]!(0);
    assertEquals(capture.mock.calls.length, 0);
  } finally {
    globalThis.requestAnimationFrame = originalFrame;
    capture.mockRestore();
    clearTranscriptViewport(session);
    f.core.resetStuckInteraction();
  }
});

test("a deferred prefix gets one near-edge presentation during a continuous wheel gesture", () => {
  const f = scrollFixture();
  let presentations = 0;
  f.refs.setDrawerCatchupStep = () => { presentations++; };
  try {
    f.core.markNativeScrollActive("wheel");
    f.refs.historyPrependDeferredRef.current = true;
    for (let offset = 100; offset < 1000; offset += 10) {
      f.el.scrollTop = -offset;
      f.onScroll();
    }
    assertEquals(presentations, 0);
    for (let offset = 1000; offset <= 1500; offset += 10) {
      f.el.scrollTop = -offset;
      f.onScroll();
    }
    assertEquals(presentations, 1);
    assertEquals(f.refs.renderPausedRef.current, true);
    assertEquals(f.refs.nativeScrollActiveRef.current, true);
    assertEquals(f.writes, []);
  } finally {
    f.core.resetStuckInteraction();
  }
});

test("a direct jump to the oldest edge of a long reply pages instead of snapping back", () => {
  const f = scrollFixture();
  const frame = globalThis.requestAnimationFrame;
  globalThis.requestAnimationFrame = () => 1;
  try {
    f.refs.stick.current = true;
    f.el.scrollTop = 0;
    f.refs.lastLayoutGeometryRef.current = { ...f.core.sGeom(), scrollHeight: 2400 };
    f.el.scrollTop = -1500;
    f.onScroll();
    assertEquals(f.requests(), 1);
    assertEquals(f.refs.stick.current, false);
    assertEquals(f.el.scrollTop, -1500);
  } finally {
    globalThis.requestAnimationFrame = frame;
    f.core.resetStuckInteraction();
  }
});

test("only movement toward history starts one early read at four screens", () => {
  const f = scrollFixture();
  try {
    Object.defineProperty(f.el, "scrollHeight", { value: 4000 });
    f.el.scrollTop = -1800;
    f.input.onTouchStart();
    assertEquals(f.requests(), 0);
    f.el.scrollTop = -1400;
    f.onScroll();
    assertEquals(f.requests(), 0);
    f.el.scrollTop = -1500;
    f.onScroll();
    assertEquals(f.requests(), 1);
    f.el.scrollTop = -1600;
    f.onScroll();
    assertEquals(f.requests(), 1);
  } finally {
    f.core.resetStuckInteraction();
  }
});

test("at the oldest edge a tap or drawer swipe waits for a vertical pull toward history", () => {
  const f = scrollFixture();
  try {
    f.el.scrollTop = -1500;
    for (const [x, y] of [[0, 0], [80, 20], [0, -40], [0, 60]] as const) {
      f.input.onTouchStart({ touches: [{ clientX: 0, clientY: 0 }] } as unknown as TouchEvent);
      f.input.onTouchEnd({ type: "touchend", changedTouches: [{ clientX: x, clientY: y }] } as unknown as TouchEvent);
      assertEquals(f.requests(), y === 60 ? 1 : 0);
    }
  } finally {
    f.core.resetStuckInteraction();
  }
});
