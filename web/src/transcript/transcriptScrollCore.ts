import { startTransition } from "react";
import { resetSticky, setSticky } from "../stickyStore";
import { markTranscriptScrollActivity } from "../transcriptRenderPacing";
import {
  captureFreezeAnchor,
  columnReverseDistanceFromLatest,
  pinTranscriptToLatest,
  restoreFreezeAnchor,
} from "../transcriptScrollAnchor";
import {
  trackAnchorRestore,
  transcriptScrollTracker,
  type ScrollGeometry,
  type TranscriptScrollContext,
  type TranscriptScrollTrigger,
} from "../transcriptScrollTelemetry";
import { transcriptScrollSettleDecision } from "../transcriptViewport";
import { createTranscriptViewportCheckpoint, saveTranscriptViewport, type getTranscriptViewport } from "../transcriptViewportStore";
import type { TranscriptSharedRefs } from "./useTranscriptSharedRefs";

export interface ScrollMutableState {
  touching: boolean;
  pointerScrolling: boolean;
  magneticArmed: boolean;
  magneticSettling: boolean;
  magneticCancelled: boolean;
  directManipulationCount: number;
  directManipulationShouldFollow: boolean;
  nativeScrollSettleTimer: number | undefined;
  directManipWatchdogTimer: number | undefined;
  inputWatchdogTimer?: number | undefined;
  driftRepinRaf: number;
  lastMousePoint: { x: number; y: number } | null;
}

interface TranscriptScrollGeometry extends ScrollGeometry {
  fromBottom: number;
}

function magneticThreshold(clientHeight: number): number {
  return Math.min(72, Math.max(44, clientHeight * 0.08));
}

function settleFollow(
  el: HTMLDivElement,
  refs: TranscriptSharedRefs,
  state: ScrollMutableState,
  geom: TranscriptScrollGeometry,
  context: () => TranscriptScrollContext,
) {
  const { stick, freezeRef, sessionIdRef, workingRef, managesScrollHistoryRef } = refs;
  const settleDecision = transcriptScrollSettleDecision({
    history: managesScrollHistoryRef.current,
    working: workingRef.current,
    detached: !stick.current,
    touching: state.touching || state.pointerScrolling,
    fromBottom: geom.fromBottom,
    threshold: magneticThreshold(geom.clientHeight),
    followHeldOff: state.magneticCancelled || (
      !stick.current && geom.fromBottom <= magneticThreshold(geom.clientHeight) &&
      (!!el.closest("[data-reader-follow-held-off]") || !!el.querySelector("[data-reader-focused-message]"))
    ),
  });
  if (settleDecision === "follow") {
    refs.prependJumpGuardRef.current = null;
    stick.current = true;
    refs.setFollowingLive(true);
    setSticky(sessionIdRef.current, true);
    freezeRef.current.key = null;
    transcriptScrollTracker(el).onFollowChanged(true, "settle_magnetic", geom, context());
  }
  return settleDecision;
}

function scheduleNativeScrollSettle(args: {
  el: HTMLDivElement;
  refs: TranscriptSharedRefs;
  state: ScrollMutableState;
  tracker: ReturnType<typeof transcriptScrollTracker>;
  sCtx: () => TranscriptScrollContext;
  sGeom: () => TranscriptScrollGeometry;
  clearDirectManipWatchdog: () => void;
  captureAnchor: () => void;
  saveViewport: () => void;
  resumePresentedTimeline: () => void;
}): void {
  const {
    el,
    refs,
    state,
    tracker,
    sCtx,
    sGeom,
    clearDirectManipWatchdog,
    captureAnchor,
    saveViewport,
    resumePresentedTimeline,
  } = args;
  const { stick, freezeRef, nativeScrollActiveRef, scheduleHistoryRelease } = refs;
  state.nativeScrollSettleTimer = globalThis.setTimeout(() => {
    const geom = sGeom();
    const settleDecision = settleFollow(el, refs, state, geom, sCtx);
    if (settleDecision === "defer") {
      state.nativeScrollSettleTimer = undefined;
      return;
    }
    state.magneticCancelled = false;
    if (settleDecision === "follow") {
      state.magneticSettling = true;
      el.scrollTo({
        top: 0,
        behavior: globalThis.matchMedia("(prefers-reduced-motion: reduce)").matches
          ? "auto"
          : "smooth",
      });
      saveViewport();
      scheduleHistoryRelease();
      state.nativeScrollSettleTimer = globalThis.setTimeout(() => {
        if (stick.current && columnReverseDistanceFromLatest(el.scrollTop) > 1) {
          pinTranscriptToLatest(el, freezeRef.current);
        }
        state.magneticSettling = false;
        state.directManipulationCount = 0;
        clearDirectManipWatchdog();
        nativeScrollActiveRef.current = false;
        resumePresentedTimeline();
        tracker.onGestureSettled("follow", sGeom(), stick.current, false, sCtx());
        state.nativeScrollSettleTimer = undefined;
      }, 360);
      return;
    }
    if (!stick.current) captureAnchor();
    if (geom.scrollHeight - geom.clientHeight - geom.fromBottom <= 2) refs.historyPrefetchArmedRef.current = true;
    saveViewport();
    state.directManipulationCount = 0;
    clearDirectManipWatchdog();
    nativeScrollActiveRef.current = false;
    resumePresentedTimeline();
    tracker.onGestureSettled(
      "detached",
      sGeom(),
      stick.current,
      freezeRef.current.key !== null,
      sCtx(),
    );
    state.nativeScrollSettleTimer = undefined;
  }, 240);
}

function createInteractionWatchdog(
  refs: TranscriptSharedRefs,
  state: ScrollMutableState,
  helpers: {
    cancelMagneticSettle: () => boolean;
    checkpoint: ReturnType<typeof createTranscriptViewportCheckpoint>;
    captureAnchor: () => void;
    saveViewport: () => void;
    clearDirectManipWatchdog: () => void;
    resumePresentedTimeline: () => void;
    tracker: ReturnType<typeof transcriptScrollTracker>;
    sGeom: () => TranscriptScrollGeometry;
    sCtx: () => TranscriptScrollContext;
  },
) {
  const { stick, freezeRef, viewportRestoreActiveRef, nativeScrollActiveRef, renderPausedRef } = refs;
  const { checkpoint, captureAnchor, saveViewport, clearDirectManipWatchdog, resumePresentedTimeline,
    tracker, sGeom, sCtx } = helpers;
  const clearInputWatchdog = (): void => {
    globalThis.clearTimeout(state.inputWatchdogTimer);
    state.inputWatchdogTimer = undefined;
  };
  const saveReaderViewport = (): void => {
    if (viewportRestoreActiveRef.current) return;
    // A tab can hide or a session can switch before the 240 ms timer fires.
    // Finish a released gesture before persisting a temporary pause.
    const el = refs.parentRef.current;
    if (el && !stick.current && checkpoint.hasPending() && state.nativeScrollSettleTimer !== undefined &&
        !state.directManipulationCount && settleFollow(el, refs, state, sGeom(), sCtx) === "follow") {
      pinTranscriptToLatest(el, freezeRef.current);
      refs.scheduleHistoryRelease();
    } else if (!stick.current) captureAnchor();
    saveViewport();
  };
  const resetStuckInteraction = (): void => {
    if (checkpoint.hasPending()) saveReaderViewport();
    helpers.cancelMagneticSettle();
    state.magneticCancelled = false;
    clearInputWatchdog();
    clearDirectManipWatchdog();
    globalThis.clearTimeout(state.nativeScrollSettleTimer);
    state.nativeScrollSettleTimer = undefined;
    state.touching = false;
    state.pointerScrolling = false;
    state.directManipulationCount = 0;
    state.directManipulationShouldFollow = false;
    nativeScrollActiveRef.current = false;
    if (renderPausedRef.current) resumePresentedTimeline();
    tracker.onGestureSettled("reset", sGeom(), stick.current, freezeRef.current.key !== null, sCtx());
  };
  const refreshInputWatchdog = (): void => {
    clearInputWatchdog();
    if (state.touching || state.pointerScrolling) {
      state.inputWatchdogTimer = globalThis.setTimeout(resetStuckInteraction, 8_000);
    }
  };
  return { clearInputWatchdog, refreshInputWatchdog, resetStuckInteraction, saveReaderViewport };
}

function createScrollGeometry(el: HTMLDivElement) {
  let lastGeometry: TranscriptScrollGeometry = {
    scrollTop: 0,
    scrollHeight: 0,
    clientHeight: 0,
    fromBottom: 0,
  };
  const sGeom = (): TranscriptScrollGeometry => {
    const scrollTop = el.scrollTop;
    lastGeometry = {
      scrollTop,
      scrollHeight: el.scrollHeight,
      clientHeight: el.clientHeight,
      fromBottom: columnReverseDistanceFromLatest(scrollTop),
    };
    return lastGeometry;
  };
  return { sGeom, lastGeometry: () => lastGeometry };
}

function interruptMagneticReturn(el: HTMLDivElement, state: ScrollMutableState, cached?: ScrollGeometry): boolean {
  if (!state.magneticSettling) return false;
  state.magneticSettling = false;
  globalThis.clearTimeout(state.nativeScrollSettleTimer);
  state.nativeScrollSettleTimer = undefined;
  // The timer can outlive the smooth scroll. At the edge there is no
  // motion left for a tap or a trailing wheel tick to interrupt.
  const top = cached?.scrollTop ?? el.scrollTop;
  if (columnReverseDistanceFromLatest(top) <= 1) return false;
  state.magneticCancelled = true;
  el.scrollTo({ top, behavior: "instant" });
  return true;
}

export function createScrollCoreHelpers(
  el: HTMLDivElement,
  desktopNavigation: boolean,
  refs: TranscriptSharedRefs,
  state: ScrollMutableState,
) {
  const {
    stick,
    setFollowingLive,
    freezeRef,
    nativeScrollActiveRef,
    viewportRestoreActiveRef,
    setMaskingViewportRestore,
    sessionIdRef,
    workingRef,
    managesScrollHistoryRef,
    renderPausedRef,
    setRenderPausedForScroll,
    setDrawerCatchupStep,
    cancelHistoryRelease,
  } = refs;
  const history = managesScrollHistoryRef.current;
  const checkpoint = createTranscriptViewportCheckpoint({
    sessionId: sessionIdRef.current,
    mode: history ? "history" : "page",
    pageId: history ? null : (refs.pageIdRef.current ?? null),
  });
  const cancelDriftRepin = (): void => {
    if (state.driftRepinRaf !== 0) {
      cancelAnimationFrame(state.driftRepinRaf);
      state.driftRepinRaf = 0;
    }
  };
  const clearDirectManipWatchdog = (): void => {
    if (state.directManipWatchdogTimer !== undefined) {
      globalThis.clearTimeout(state.directManipWatchdogTimer);
      state.directManipWatchdogTimer = undefined;
    }
  };
  const tracker = transcriptScrollTracker(el);
  const sCtx = (): TranscriptScrollContext => ({
    sessionId: sessionIdRef.current,
    mode: managesScrollHistoryRef.current ? "history" : "page",
    working: workingRef.current,
    windowLive: false,
    itemsCount: 0,
  });
  const { sGeom, lastGeometry } = createScrollGeometry(el);
  const cancelMagneticSettle = (cached?: ScrollGeometry) => interruptMagneticReturn(el, state, cached);
  const detach = (trigger: TranscriptScrollTrigger, geom?: ScrollGeometry): void => {
    cancelMagneticSettle();
    state.directManipulationShouldFollow = false;
    cancelHistoryRelease();
    if (!stick.current) return;
    stick.current = false;
    if (
      trigger === "wheel" || trigger === "touch" ||
      (refs.initialHistory?.windowed && (trigger === "keyboard" || trigger === "desktop_nav"))
    ) refs.expandRecycledRowsRef.current(false);
    setFollowingLive(false);
    setSticky(sessionIdRef.current, false);
    tracker.onFollowChanged(false, trigger, geom ?? sGeom(), sCtx());
  };
  const captureAnchor = (): void => {
    captureFreezeAnchor(el, freezeRef.current);
  };
  const saveViewport = (): void => {
    checkpoint.save(el.scrollTop, stick.current, freezeRef.current);
  };
  const restoreAnchor = (): void => {
    const top0 = el.scrollTop;
    const hadKey = freezeRef.current.key !== null;
    restoreFreezeAnchor(el, freezeRef.current);
    trackAnchorRestore(el, "resize", hadKey, top0, sCtx());
  };
  const resumePresentedTimeline = (): void => {
    renderPausedRef.current = false;
    startTransition(() => {
      setRenderPausedForScroll(false);
      setDrawerCatchupStep((step) => step + 1);
    });
  };
  const interaction = createInteractionWatchdog(refs, state, {
    cancelMagneticSettle, checkpoint, captureAnchor, saveViewport, clearDirectManipWatchdog,
    resumePresentedTimeline, tracker, sGeom, sCtx,
  });
  const markNativeScrollActive = (
    trigger: TranscriptScrollTrigger,
    geom?: TranscriptScrollGeometry,
  ): void => {
    if (cancelMagneticSettle(trigger === "wheel" ? geom : undefined)) detach(trigger, geom);
    interaction.refreshInputWatchdog();
    cancelDriftRepin();
    if (viewportRestoreActiveRef.current) {
      refs.cancelViewportRestoreRef?.current();
      viewportRestoreActiveRef.current = false;
      setMaskingViewportRestore(false);
    }
    cancelHistoryRelease();
    markTranscriptScrollActivity();
    nativeScrollActiveRef.current = true;
    renderPausedRef.current = true;
    tracker.onGestureActivity(trigger, geom ?? sGeom(), stick.current, true, sCtx());
    freezeRef.current.self = false;
    if (state.nativeScrollSettleTimer !== undefined) {
      globalThis.clearTimeout(state.nativeScrollSettleTimer);
    }
    scheduleNativeScrollSettle({
      el,
      refs,
      state,
      tracker,
      sCtx,
      sGeom,
      clearDirectManipWatchdog,
      captureAnchor,
      saveViewport,
      resumePresentedTimeline,
    });
  };
  return {
    desktopNavigation,
    cancelMagneticSettle,
    ...interaction,
    cancelDriftRepin,
    clearDirectManipWatchdog,
    magneticThreshold,
    tracker,
    sCtx,
    sGeom,
    lastGeometry: () => refs.lastLayoutGeometryRef.current ?? lastGeometry(),
    checkpoint,
    detach,
    captureAnchor,
    saveViewport,
    restoreAnchor,
    resumePresentedTimeline,
    markNativeScrollActive,
  };
}

export type ScrollCoreHelpers = ReturnType<typeof createScrollCoreHelpers>;

export function bindScrollInteractionReset(target: EventTarget, reset: () => void): () => void {
  target.addEventListener("blur", reset);
  target.addEventListener("pagehide", reset);
  return () => {
    target.removeEventListener("blur", reset);
    target.removeEventListener("pagehide", reset);
  };
}

export interface RestoreHydration {
  loading: boolean;
  itemsCount: number;
  oldestLoadedSeq: number | null;
  backfillingViewport: boolean;
}

export interface RestoreLoopArgs {
  sessionId: string;
  mode: "history" | "page";
  saved: ReturnType<typeof getTranscriptViewport>;
  canRestore: boolean;
  restoreOffset: boolean;
  refs: TranscriptSharedRefs;
  hydrationRef: React.RefObject<RestoreHydration>;
  scrollbackFillRunRef: React.MutableRefObject<number>;
  scrollbackFillActiveRef: React.MutableRefObject<boolean>;
  setScrollbackLoading: React.Dispatch<React.SetStateAction<boolean>>;
}

export function finishRestorePosition(args: RestoreLoopArgs, el: HTMLElement | null, timedOut: boolean, settledAnchorTop: number | null): void {
  const { refs, sessionId, mode, saved } = args;
  const { stick, freezeRef, setFollowingLive } = refs;
  if (timedOut && mode === "history") {
    args.scrollbackFillRunRef.current += 1;
    args.scrollbackFillActiveRef.current = false;
    refs.scrollbackBoundaryRef.current.requested = true;
    args.setScrollbackLoading(false);
    stick.current = true;
    setFollowingLive(true);
    resetSticky(sessionId);
    freezeRef.current.key = null;
    if (el) pinTranscriptToLatest(el, freezeRef.current);
    saveTranscriptViewport({
      sessionId, mode, pageId: null, anchorKey: null, anchorOffset: 0, scrollOffset: 0, following: true,
    });
  } else if (settledAnchorTop !== null) {
    freezeRef.current.top = settledAnchorTop;
  } else if (el && args.restoreOffset && !timedOut) {
    // Replace the stale key with the actual reading position. Late history
    // and layout updates must preserve this row, not the vanished anchor.
    freezeRef.current.self = false;
    captureFreezeAnchor(el, freezeRef.current);
    saveTranscriptViewport({
      sessionId, mode, pageId: saved?.pageId ?? null,
      anchorAttr: freezeRef.current.attr, anchorKey: freezeRef.current.key,
      anchorOffset: freezeRef.current.top, scrollOffset: el.scrollTop, following: false,
    });
  }
}

// Horizontal translation preserves the settled reading row. If it interrupted
// vertical momentum, persist the pending offset now and refresh the row before
// the catch-up frame, once the moving styles have been removed.
export function checkpointAfterSwipe(
  el: HTMLDivElement,
  refs: TranscriptSharedRefs,
  core: ScrollCoreHelpers,
): void {
  if (!core.checkpoint.hasPending()) {
    const cached = core.lastGeometry();
    if (cached.clientHeight > 0) core.checkpoint.save(cached.scrollTop, false, refs.freezeRef.current);
    return;
  }
  core.checkpoint.savePending(false, refs.freezeRef.current);
  const session = refs.sessionIdRef.current;
  requestAnimationFrame(() => {
    if (
      refs.parentRef.current !== el || refs.sessionIdRef.current !== session ||
      refs.nativeScrollActiveRef.current || refs.viewportRestoreActiveRef.current || refs.stick.current
    ) return;
    core.captureAnchor();
    core.saveViewport();
  });
}
