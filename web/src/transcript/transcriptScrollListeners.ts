import { startTransition, useEffect, useLayoutEffect } from "react";
import { magneticHaptic } from "../haptic";
import { isImeKeyEvent } from "../imeKey";
import { getSticky, requestStickToBottom, setSticky, subscribeSticky } from "../stickyStore";
import {
  canNestedElementScrollVertically,
  classifyNonReaderFollowScroll,
  keyLeavesLatest,
  keyMovesTranscriptViewport,
  shouldFollowAtBottomEdge,
  shouldRestoreDetachedAnchor,
  transcriptScrollHasReaderIntent,
  wheelLeavesLatest,
} from "../transcriptFollowIntent";
import { markTranscriptScrollActivity } from "../transcriptRenderPacing";
import {
  columnReverseDistanceFromLatest,
  desktopTranscriptScrollSteps,
  pinTranscriptToLatest,
  scrollColumnReverseAway,
  scrollColumnReverseTowardLatest,
} from "../transcriptScrollAnchor";
import type { TranscriptScrollTrigger } from "../transcriptScrollTelemetry";
import { deferHistoryPrepend, historyPrefetchTransition, magneticHapticTransition, wheelHistoryPrefetch } from "../transcriptViewport";
import { VIEWPORT_BACKFILL_PAGE_LIMIT } from "./TranscriptTailIndicators";
import {
  bindScrollInteractionReset,
  checkpointAfterSwipe,
  createScrollCoreHelpers,
  type ScrollCoreHelpers,
  type ScrollMutableState,
} from "./transcriptScrollCore";
import { recoverPendingPrepend, requestTranscriptOldest, type TranscriptSharedRefs, type PrependJumpRefs } from "./useTranscriptSharedRefs";

export { bindScrollInteractionReset } from "./transcriptScrollCore";

function createDirectManipulationHandlers(
  el: HTMLDivElement,
  refs: TranscriptSharedRefs,
  state: ScrollMutableState,
  core: ScrollCoreHelpers,
  resetStuckInteraction: () => void,
) {
  const {
    stick,
    setFollowingLive,
    freezeRef,
    nativeScrollActiveRef,
    viewportRestoreActiveRef,
    setMaskingViewportRestore,
    sessionIdRef,
    renderPausedRef,
    drawerCatchupActiveRef,
    startDrawerCatchupRef,
    cancelHistoryRelease,
    scheduleHistoryRelease,
  } = refs;
  const { clearDirectManipWatchdog, tracker, sCtx, lastGeometry, checkpoint } = core;
  const onDirectManipulationStart = (): void => {
    if (core.cancelMagneticSettle(lastGeometry())) core.detach("direct_manip", lastGeometry());
    refs.cancelViewportRestoreRef?.current();
    viewportRestoreActiveRef.current = false;
    setMaskingViewportRestore(false);
    drawerCatchupActiveRef.current = false;
    cancelHistoryRelease();
    markTranscriptScrollActivity();
    if (state.directManipulationCount === 0) {
      state.directManipulationShouldFollow = stick.current;
    }
    state.directManipulationCount += 1;
    nativeScrollActiveRef.current = true;
    renderPausedRef.current = true;
    tracker.onGestureActivity("direct_manip", lastGeometry(), stick.current, true, sCtx());
    freezeRef.current.self = false;
    if (state.nativeScrollSettleTimer !== undefined) {
      globalThis.clearTimeout(state.nativeScrollSettleTimer);
      state.nativeScrollSettleTimer = undefined;
    }
    clearDirectManipWatchdog();
    state.directManipWatchdogTimer = globalThis.setTimeout(() => {
      state.directManipWatchdogTimer = undefined;
      if (state.directManipulationCount > 0) resetStuckInteraction();
    }, 10_000);
  };
  const onDirectManipulationEnd = (): void => {
    if (state.directManipulationCount === 0) return;
    state.directManipulationCount -= 1;
    if (state.directManipulationCount > 0) return;
    clearDirectManipWatchdog();
    if (state.directManipulationShouldFollow) {
      const was = stick.current;
      refs.prependJumpGuardRef.current = null;
      stick.current = true;
      setFollowingLive(true);
      setSticky(sessionIdRef.current, true);
      freezeRef.current.key = null;
      if (!was) tracker.onFollowChanged(true, "direct_manip", lastGeometry(), sCtx());
      checkpoint.save(0, true);
      scheduleHistoryRelease();
    } else {
      checkpointAfterSwipe(el, refs, core);
    }
    state.directManipulationShouldFollow = false;
    nativeScrollActiveRef.current = false;
    tracker.onGestureSettled(
      "direct_manip_end",
      lastGeometry(),
      stick.current,
      freezeRef.current.key !== null,
      sCtx(),
    );
    startDrawerCatchupRef.current();
  };
  return { onDirectManipulationStart, onDirectManipulationEnd };
}

export function createInputScrollHandlers(
  el: HTMLDivElement,
  refs: TranscriptSharedRefs,
  state: ScrollMutableState,
  core: ScrollCoreHelpers,
) {
  const {
    stick,
    nativeScrollActiveRef,
    managesScrollHistoryRef,
    historyPrefetchArmedRef,
    requestOlderPageRef,
    drawerCatchupActiveRef,
  } = refs;
  const { detach, markNativeScrollActive, sGeom } = core;
  let edgeTouch: Touch | undefined;
  const onTouchStart = (event?: TouchEvent): void => {
    // A real transcript scroll supersedes an in-flight drawer catch-up. The
    // native-scroll settle path will atomically adopt the latest canonical
    // timeline after the reader's gesture ends.
    drawerCatchupActiveRef.current = false;
    state.touching = true;
    // Each new finger gesture is one explicit request opportunity. A page
    // landing while the reader remains near the beginning must not recursively
    // drain the transcript, but the next upward swipe should fetch the next
    // page without first forcing the reader away from the threshold.
    historyPrefetchArmedRef.current = true;
    const cached = refs.lastLayoutGeometryRef.current;
    const geom = cached ? { ...cached, fromBottom: columnReverseDistanceFromLatest(cached.scrollTop) } : sGeom();
    markNativeScrollActive("touch", geom);
    // At the hard stop there may be no scroll event. Wait for direction.
    edgeTouch = !stick.current && event?.touches.length === 1 &&
      geom.scrollHeight - geom.clientHeight - geom.fromBottom <= 2 ? event.touches[0] : undefined;
  };
  const onTouchEnd = (event?: TouchEvent): void => {
    const end = event?.type === "touchend" && event.changedTouches[0];
    if (edgeTouch && end && !state.directManipulationCount && historyPrefetchArmedRef.current &&
        end.clientY - edgeTouch.clientY > Math.max(8, Math.abs(end.clientX - edgeTouch.clientX))) {
      const geom = sGeom();
      if (geom.scrollHeight - geom.clientHeight - geom.fromBottom <= 2)
        updateHistoryEdge(refs, 0, geom.clientHeight, true);
    }
    edgeTouch = undefined;
    state.touching = false;
    core.refreshInputWatchdog();
    if (nativeScrollActiveRef.current && state.directManipulationCount === 0) {
      markNativeScrollActive("touch");
    }
  };
  const { resetStuckInteraction } = core;
  const { onDirectManipulationStart, onDirectManipulationEnd } = createDirectManipulationHandlers(
    el,
    refs,
    state,
    core,
    resetStuckInteraction,
  );
  const onWheel = (event: WheelEvent): void => {
    const geom = sGeom();
    markNativeScrollActive("wheel", geom);
    if (!wheelLeavesLatest(event.deltaY, event.deltaX)) return;
    const paging = refs.pagingRef.current;
    const prefetch =
      managesScrollHistoryRef.current &&
      paging &&
      !paging.reachedStart &&
      paging.beforeSeq !== null &&
      wheelHistoryPrefetch(historyPrefetchArmedRef.current, geom.scrollHeight - geom.clientHeight - geom.fromBottom);
    if (!stick.current && !prefetch) return;
    if (canNestedElementScrollVertically(event.target, el, event.deltaY)) return;
    detach("wheel", geom);
    // A short tail can be at the oldest edge without producing a scroll
    // event. Page on the input itself when there is more history.
    if (prefetch) {
      historyPrefetchArmedRef.current = false;
      refs.scrollbackRetryCountRef.current = 0;
      requestOlderPageRef.current();
    }
  };
  const onPointerDown = (event: PointerEvent): void => {
    if (state.magneticSettling) markNativeScrollActive("pointer_scrollbar");
    if (event.pointerType !== "mouse" || event.button !== 0) return;
    const rect = el.getBoundingClientRect();
    const scrollbarWidth = Math.max(16, el.offsetWidth - el.clientWidth);
    if (event.clientX < rect.right - scrollbarWidth) return;
    refs.expandRecycledRowsRef.current(true);
    state.pointerScrolling = true;
    markNativeScrollActive("pointer_scrollbar");
  };
  const onPointerEnd = (): void => {
    if (!state.pointerScrolling) return;
    state.pointerScrolling = false;
    core.refreshInputWatchdog();
    if (nativeScrollActiveRef.current && state.directManipulationCount === 0) {
      markNativeScrollActive("pointer_scrollbar");
    }
  };
  const onPointerMove = (event: PointerEvent): void => {
    if (event.pointerType === "mouse")
      state.lastMousePoint = { x: event.clientX, y: event.clientY };
    if (state.pointerScrolling && event.buttons === 0) onPointerEnd();
    else if (state.pointerScrolling) core.refreshInputWatchdog();
  };
  const onKeyDown = (event: KeyboardEvent): void => {
    if (isImeKeyEvent(event)) return;
    if (event.key === "Home" || event.key === "End") refs.prependJumpGuardRef.current = null;
    if (event.key === "Home") refs.expandRecycledRowsRef.current(true);
    if (state.magneticSettling || keyMovesTranscriptViewport(event)) markNativeScrollActive("keyboard");
    if (keyLeavesLatest(event)) detach("keyboard");
  };
  const onNestedScroll = (event: Event): void => {
    if (!state.directManipulationCount && !state.magneticSettling && event.target !== el && (state.touching || nativeScrollActiveRef.current)) {
      markNativeScrollActive("nested_scroll");
    }
  };
  return {
    onTouchStart,
    onTouchEnd,
    resetStuckInteraction,
    onDirectManipulationStart,
    onDirectManipulationEnd,
    onWheel,
    onPointerDown,
    onPointerEnd,
    onPointerMove,
    onKeyDown,
    onNestedScroll,
  };
}

export function recoverAsyncPrepend(
  el: HTMLDivElement, refs: PrependJumpRefs, core: Pick<ScrollCoreHelpers, "sCtx" | "sGeom">,
  previous: ReturnType<ScrollCoreHelpers["lastGeometry"]>,
  geom: ReturnType<ScrollCoreHelpers["sGeom"]>,
): boolean {
  const guard = refs.prependJumpGuardRef.current;
  refs.lastLayoutGeometryRef.current = geom;
  if (!guard) return false;
  if (refs.stick.current || refs.viewportRestoreActiveRef.current || performance.now() > guard.expiresAt) {
    refs.prependJumpGuardRef.current = null;
    return false;
  }
  if (!recoverPendingPrepend(el, refs, previous, geom, core.sCtx(), "scroll")) return false;
  refs.lastLayoutGeometryRef.current = core.sGeom();
  return true;
}

function updateHistoryEdge(refs: TranscriptSharedRefs, fromTop: number, clientHeight: number, towardHistory: boolean): void {
  // An older prefix can arrive while still far away. Crossing its reveal
  // threshold needs one presentation pass even if the store stays quiet.
  if (refs.historyPrependDeferredRef.current && !deferHistoryPrepend(true, fromTop, clientHeight)) {
    refs.historyPrependDeferredRef.current = false;
    startTransition(() => refs.setDrawerCatchupStep((step) => step + 1));
  }
  // Re-arm on the way back out, but never start a read in that direction.
  const threshold = clientHeight * 5;
  if (!towardHistory && fromTop < threshold) return;
  const prefetch = historyPrefetchTransition({
    managed: refs.managesScrollHistoryRef.current,
    detached: !refs.stick.current,
    armed: refs.historyPrefetchArmedRef.current,
    fromTop,
    threshold,
  });
  refs.historyPrefetchArmedRef.current = prefetch.armed;
  if (prefetch.request) refs.requestOlderPageRef.current();
}

export function createOnScrollHandler(
  el: HTMLDivElement,
  refs: TranscriptSharedRefs,
  state: ScrollMutableState,
  core: ScrollCoreHelpers,
): () => void {
  const {
    stick,
    freezeRef,
    nativeScrollActiveRef,
    viewportRestoreActiveRef,
    workingRef,
    managesScrollHistoryRef,
    magneticHapticsRef,
    reportScrollableRef,
  } = refs;
  const {
    magneticThreshold, tracker, sCtx, sGeom,
    detach,
    checkpoint,
    markNativeScrollActive,
  } = core;
  return (): void => {
    if (state.directManipulationCount > 0) return;
    if (state.touching || state.pointerScrolling) core.refreshInputWatchdog();
    const prevGeom = core.lastGeometry();
    const previous = refs.lastLayoutGeometryRef.current ?? prevGeom;
    const geom = sGeom();
    if (recoverAsyncPrepend(el, refs, core, prevGeom, geom) || state.magneticSettling) return;
    const overflowing = geom.scrollHeight > geom.clientHeight + 1;
    if (freezeRef.current.self) {
      freezeRef.current.self = false;
      tracker.onScrollSample(
        geom,
        {
          following: stick.current,
          nativeScrollActive: nativeScrollActiveRef.current,
          viewportRestoreActive: viewportRestoreActiveRef.current,
          selfCorrection: true,
          hadReaderIntent: false,
        },
        sCtx(),
      );
      return;
    }
    if (viewportRestoreActiveRef.current) {
      tracker.onScrollSample(
        geom,
        {
          following: stick.current,
          nativeScrollActive: nativeScrollActiveRef.current,
          viewportRestoreActive: true,
          selfCorrection: false,
          hadReaderIntent: false,
        },
        sCtx(),
      );
      reportScrollableRef.current(overflowing);
      return;
    }
    // A full jump to the top can send only scroll. Markdown may have
    // changed the content height since the last layout sample.
    const towardHistory = geom.scrollTop < previous.scrollTop;
    const fromTop = geom.scrollHeight - geom.clientHeight - geom.fromBottom;
    const paging = refs.pagingRef.current;
    const jumpedToStart = Math.abs(fromTop) <= 1 && previous.scrollTop - geom.scrollTop > geom.clientHeight &&
      previous.clientHeight === geom.clientHeight &&
      managesScrollHistoryRef.current && !!paging && !paging.reachedStart && paging.beforeSeq !== null;
    const readerOwned = jumpedToStart || transcriptScrollHasReaderIntent({
      nativeScrollActive: nativeScrollActiveRef.current,
      touchActive: state.touching,
      pointerActive: state.pointerScrolling,
      directManipulationActive: state.directManipulationCount > 0,
    });
    tracker.onScrollSample(
      geom,
      {
        following: stick.current,
        nativeScrollActive: nativeScrollActiveRef.current,
        viewportRestoreActive: false,
        selfCorrection: false,
        hadReaderIntent: readerOwned,
      },
      sCtx(),
    );
    const trig: TranscriptScrollTrigger = state.touching
      ? "touch"
      : state.pointerScrolling
        ? "pointer_scrollbar"
        : "unknown";
    if (readerOwned) markNativeScrollActive(trig, geom);
    const { fromBottom } = geom;
    if (readerOwned && fromBottom > 1 && stick.current) detach(trig, geom);
    if (!readerOwned) {
      const nonReader = classifyNonReaderFollowScroll({
        el,
        following: stick.current,
        readerOwned,
        fromBottom,
        lastMousePoint: state.lastMousePoint,
      });
      if (nonReader === "scrollbar_drag") {
        refs.expandRecycledRowsRef.current(true);
        markNativeScrollActive("pointer_scrollbar", geom);
        detach("pointer_scrollbar", geom);
      } else {
        if (nonReader === "recover_drift") {
          pinTranscriptToLatest(el, freezeRef.current);
          if (state.driftRepinRaf === 0) {
            state.driftRepinRaf = requestAnimationFrame(() => {
              state.driftRepinRaf = 0;
              if (
                stick.current &&
                !nativeScrollActiveRef.current &&
                !viewportRestoreActiveRef.current &&
                columnReverseDistanceFromLatest(el.scrollTop) > 1
              ) {
                pinTranscriptToLatest(el, freezeRef.current);
              }
            });
          }
        } else if (!stick.current) {
          // Browser compensation and anchor restores already preserve the
          // reading row. Remember geometry without a new hit test or write.
          checkpoint.remember(geom.scrollTop, false);
        }
        reportScrollableRef.current(overflowing);
        return;
      }
    }
    const threshold = magneticThreshold(geom.clientHeight);
    const insideMagneticZone =
      !stick.current &&
      (managesScrollHistoryRef.current || workingRef.current) &&
      fromBottom <= threshold;
    const magnetic = magneticHapticTransition(state.magneticArmed, fromBottom, threshold);
    if (insideMagneticZone && magnetic.fire && magneticHapticsRef.current) magneticHaptic();
    state.magneticArmed = magnetic.armed;
    // While native momentum owns the viewport, save only the last scalar
    // sample. The settle/navigation handoff captures and persists the anchor.
    checkpoint.remember(geom.scrollTop, true);
    updateHistoryEdge(refs, fromTop, geom.clientHeight, towardHistory);
    reportScrollableRef.current(overflowing);
  };
}

export interface DesktopMessageJumpRequest {
  /** A canonical key from the loaded transcript, never a server cursor. */
  readonly key: string;
  readonly onSettled: () => void;
}

function createMessageJumpHandler(
  el: HTMLDivElement,
  refs: TranscriptSharedRefs,
  core: ScrollCoreHelpers,
) {
  let pending: DesktopMessageJumpRequest | undefined;
  let frame = 0;
  const cancel = (request?: DesktopMessageJumpRequest) => {
    if (request && pending !== request) return;
    cancelAnimationFrame(frame);
    pending = undefined;
  };
  const start = (request: DesktopMessageJumpRequest) => {
    cancel();
    pending = request;
    refs.prependJumpGuardRef.current = null;
    core.markNativeScrollActive("desktop_nav");
    core.detach("desktop_nav");
    refs.freezeRef.current.key = null;
    // Expand only the retained local rows. The target may be behind the
    // live window's recycled spacer; jumping must not request history.
    refs.expandRecycledRowsRef.current(true);
    refs.historyPrefetchArmedRef.current = false;
    let attempts = 0;
    const seek = () => {
      if (pending !== request) return;
      const row = el.querySelector<HTMLElement>(`[data-key="${CSS.escape(request.key)}"]`);
      if (row) {
        core.markNativeScrollActive("desktop_nav");
        row.focus({ preventScroll: true });
        // Let the native scroller resolve column-reverse offsets and its
        // scroll padding (including the floating dock clearance).
        row.scrollIntoView({
          block: row.getBoundingClientRect().height < el.clientHeight ? "center" : "start",
          inline: "nearest",
          behavior: globalThis.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth",
        });
      } else if (++attempts < 120) {
        frame = requestAnimationFrame(seek);
        return;
      }
      pending = undefined;
      request.onSettled();
    };
    frame = requestAnimationFrame(seek);
  };
  return { start, cancel };
}

export function createNavigationScrollHandlers(
  el: HTMLDivElement,
  refs: TranscriptSharedRefs,
  state: ScrollMutableState,
  core: ScrollCoreHelpers,
) {
  const {
    stick,
    setFollowingLive,
    freezeRef,
    sessionIdRef,
    workingRef,
    managesScrollHistoryRef,
    scheduleHistoryRelease,
  } = refs;
  const { tracker, sCtx, sGeom, detach, markNativeScrollActive } =
    core;
  const messageJump = createMessageJumpHandler(el, refs, core);
  const onScroll = createOnScrollHandler(el, refs, state, core);
  const scrollAway = (distance: number): void => {
    markNativeScrollActive("desktop_nav");
    detach("desktop_nav");
    scrollColumnReverseAway(el, distance);
  };
  const scrollTowardLatest = (distance: number): void => {
    markNativeScrollActive("desktop_nav");
    if (
      scrollColumnReverseTowardLatest(el, distance, freezeRef.current) &&
      shouldFollowAtBottomEdge(managesScrollHistoryRef.current, workingRef.current)
    ) {
      const was = stick.current;
      refs.prependJumpGuardRef.current = null;
      stick.current = true;
      setFollowingLive(true);
      setSticky(sessionIdRef.current, true);
      freezeRef.current.key = null;
      if (!was) tracker.onFollowChanged(true, "desktop_nav", sGeom(), sCtx());
      scheduleHistoryRelease();
    }
  };
  const followLatest = (): void => {
    markNativeScrollActive("desktop_nav");
    const was = stick.current;
    refs.prependJumpGuardRef.current = null;
    stick.current = true;
    setFollowingLive(true);
    freezeRef.current.key = null;
    if (!was) tracker.onFollowChanged(true, "desktop_nav", sGeom(), sCtx());
    scheduleHistoryRelease();
    requestStickToBottom(sessionIdRef.current);
  };
  const onExploreCurrentPageBottom = (rawEvent: Event): void => {
    const requestedSessionId = (rawEvent as CustomEvent<{ sessionId?: string }>).detail?.sessionId;
    if (requestedSessionId !== sessionIdRef.current) return;
    if (workingRef.current) {
      if (stick.current && columnReverseDistanceFromLatest(el.scrollTop) <= 1) {
        detach("explore_page_bottom");
      } else {
        followLatest();
      }
      return;
    }
    refs.prependJumpGuardRef.current = null;
    markNativeScrollActive("explore_page_bottom");
    freezeRef.current.key = null;
    el.scrollTo({ top: 0, behavior: "smooth" });
  };
  const onExplorePageStart = (rawEvent: Event): void => {
    const requestedSessionId = (rawEvent as CustomEvent<{ sessionId?: string }>).detail?.sessionId;
    if (requestedSessionId !== sessionIdRef.current) return;
    refs.prependJumpGuardRef.current = null;
    refs.expandRecycledRowsRef.current(true);
    detach("explore_page_start");
    freezeRef.current.key = null;
  };
  const onDesktopNavigation = (rawEvent: Event): void => {
    const { action, request } =
      (rawEvent as CustomEvent<{ action?: string; request?: DesktopMessageJumpRequest }>).detail ?? {};
    if (action === "jump-message" && request) {
      messageJump.start(request);
      return;
    }
    if (action === "cancel-message-jump" && request) {
      messageJump.cancel(request);
      return;
    }
    messageJump.cancel();
    const { line, halfPage, page } = desktopTranscriptScrollSteps(el);
    if (action === "line-up") scrollAway(line);
    else if (action === "line-down") scrollTowardLatest(line);
    else if (action === "half-page-up") scrollAway(halfPage);
    else if (action === "half-page-down") scrollTowardLatest(halfPage);
    else if (action === "page-up") scrollAway(page);
    else if (action === "page-down") scrollTowardLatest(page);
    else if (action === "oldest") {
      markNativeScrollActive("desktop_nav");
      detach("desktop_nav");
      requestTranscriptOldest(refs, "auto");
    } else if (action === "latest") followLatest();
    else if (action === "toggle-following") {
      if (stick.current && columnReverseDistanceFromLatest(el.scrollTop) <= 1) {
        detach("desktop_nav");
      } else {
        followLatest();
      }
    }
  };
  return {
    onScroll,
    onExploreCurrentPageBottom,
    onExplorePageStart,
    onSaveViewport: core.saveReaderViewport,
    onDesktopNavigation,
    cancelMessageJump: messageJump.cancel,
  };
}

function observeTranscriptViewport(
  el: HTMLDivElement,
  desktopNavigation: boolean,
  refs: TranscriptSharedRefs,
  state: ScrollMutableState,
  restoreAnchor: () => void,
): () => void {
  let roRaf = 0;
  let roTries = 0;
  const repin = (): void => {
    roRaf = 0;
    if (
      !refs.stick.current ||
      state.touching ||
      state.pointerScrolling ||
      refs.nativeScrollActiveRef.current
    ) return;
    pinTranscriptToLatest(el, refs.freezeRef.current);
    if (++roTries < 5) roRaf = requestAnimationFrame(repin);
  };
  const ro = new ResizeObserver(() => {
    const previousHeight = refs.viewportHeightRef.current;
    const nextHeight = el.clientHeight;
    refs.viewportHeightRef.current = nextHeight;
    refs.reportScrollableRef.current(el.scrollHeight > nextHeight + 1);
    if (!desktopNavigation && previousHeight !== null && nextHeight > previousHeight + 1) {
      refs.viewportBackfillAllowanceRef.current = VIEWPORT_BACKFILL_PAGE_LIMIT;
      refs.setViewportBackfillPaused(false);
      refs.requestViewportBackfillRef.current(true);
    }
    if (!refs.stick.current) {
      if (shouldRestoreDetachedAnchor(desktopNavigation, refs.nativeScrollActiveRef.current)) {
        restoreAnchor();
      }
      return;
    }
    roTries = 0;
    if (roRaf === 0) roRaf = requestAnimationFrame(repin);
  });
  ro.observe(el);
  return () => {
    ro.disconnect();
    if (roRaf !== 0) cancelAnimationFrame(roRaf);
  };
}

function bindTranscriptScrollListeners(
  desktopNavigation: boolean,
  refs: TranscriptSharedRefs,
): (() => void) | undefined {
  const el = refs.parentRef.current;
  if (!el) return undefined;
  const state: ScrollMutableState = {
    touching: false,
    pointerScrolling: false,
    magneticArmed: false,
    magneticSettling: false,
    magneticCancelled: false,
    directManipulationCount: 0,
    directManipulationShouldFollow: false,
    nativeScrollSettleTimer: undefined,
    directManipWatchdogTimer: undefined,
    driftRepinRaf: 0,
    lastMousePoint: null,
  };
  const core = createScrollCoreHelpers(el, desktopNavigation, refs, state);
  const input = createInputScrollHandlers(el, refs, state, core);
  const nav = createNavigationScrollHandlers(el, refs, state, core);
  refs.prepareExplicitFollowRef.current = (): void => {
    core.cancelMagneticSettle();
    state.magneticCancelled = false;
    core.checkpoint.discard();
    core.cancelDriftRepin();
    if (state.nativeScrollSettleTimer !== undefined) {
      globalThis.clearTimeout(state.nativeScrollSettleTimer);
      state.nativeScrollSettleTimer = undefined;
    }
    core.clearInputWatchdog();
    state.touching = false;
    state.pointerScrolling = false;
    state.directManipulationShouldFollow = true;
    refs.nativeScrollActiveRef.current = false;
    core.tracker.onGestureSettled("reset", core.sGeom(), refs.stick.current, false, core.sCtx());
  };
  el.addEventListener("wheel", input.onWheel, { passive: true });
  el.addEventListener("pointerdown", input.onPointerDown, { passive: true });
  el.addEventListener("touchstart", input.onTouchStart, { passive: true });
  el.addEventListener("touchmove", core.refreshInputWatchdog, { passive: true });
  el.addEventListener("touchend", input.onTouchEnd, { passive: true });
  el.addEventListener("touchcancel", input.onTouchEnd, { passive: true });
  el.addEventListener("scroll", nav.onScroll, { passive: true });
  el.addEventListener("scroll", input.onNestedScroll, { capture: true, passive: true });
  globalThis.addEventListener("pointermove", input.onPointerMove, { passive: true });
  globalThis.addEventListener("pointerup", input.onPointerEnd);
  globalThis.addEventListener("pointercancel", input.onPointerEnd);
  const unbindReset = bindScrollInteractionReset(globalThis, input.resetStuckInteraction);
  const onVisibilityHide = (): void => {
    if (document.hidden) input.resetStuckInteraction();
  };
  document.addEventListener("visibilitychange", onVisibilityHide);
  const unsubscribeSticky = subscribeSticky(() => {
    if (!getSticky(refs.sessionIdRef.current) && refs.stick.current) {
      const magnetic = state.magneticSettling;
      core.detach("sticky_store");
      if (magnetic) core.markNativeScrollActive("sticky_store");
    }
  });
  el.addEventListener("cowboy:desktop-transcript-nav", nav.onDesktopNavigation);
  globalThis.addEventListener("cowboy:explore-current-page-bottom", nav.onExploreCurrentPageBottom);
  globalThis.addEventListener("cowboy:explore-page-start", nav.onExplorePageStart);
  globalThis.addEventListener("cowboy:transcript-save-viewport", nav.onSaveViewport);
  globalThis.addEventListener(
    "cowboy:transcript-direct-manipulation-start",
    input.onDirectManipulationStart,
  );
  globalThis.addEventListener(
    "cowboy:transcript-direct-manipulation-end",
    input.onDirectManipulationEnd,
  );
  el.addEventListener("keydown", input.onKeyDown);
  const stopObserving = observeTranscriptViewport(el, desktopNavigation, refs, state, core.restoreAnchor);
  return () => {
    el.removeEventListener("wheel", input.onWheel);
    el.removeEventListener("pointerdown", input.onPointerDown);
    el.removeEventListener("touchstart", input.onTouchStart);
    el.removeEventListener("touchmove", core.refreshInputWatchdog);
    el.removeEventListener("touchend", input.onTouchEnd);
    el.removeEventListener("touchcancel", input.onTouchEnd);
    el.removeEventListener("scroll", nav.onScroll);
    el.removeEventListener("scroll", input.onNestedScroll, true);
    globalThis.removeEventListener("pointermove", input.onPointerMove);
    globalThis.removeEventListener("pointerup", input.onPointerEnd);
    globalThis.removeEventListener("pointercancel", input.onPointerEnd);
    unbindReset();
    unsubscribeSticky();
    el.removeEventListener("cowboy:desktop-transcript-nav", nav.onDesktopNavigation);
    nav.cancelMessageJump();
    globalThis.removeEventListener(
      "cowboy:explore-current-page-bottom",
      nav.onExploreCurrentPageBottom,
    );
    globalThis.removeEventListener("cowboy:explore-page-start", nav.onExplorePageStart);
    globalThis.removeEventListener("cowboy:transcript-save-viewport", nav.onSaveViewport);
    globalThis.removeEventListener(
      "cowboy:transcript-direct-manipulation-start",
      input.onDirectManipulationStart,
    );
    globalThis.removeEventListener(
      "cowboy:transcript-direct-manipulation-end",
      input.onDirectManipulationEnd,
    );
    el.removeEventListener("keydown", input.onKeyDown);
    stopObserving();
    document.removeEventListener("visibilitychange", onVisibilityHide);
    refs.prepareExplicitFollowRef.current = () => undefined;
    core.cancelMagneticSettle();
    core.clearInputWatchdog();
    core.clearDirectManipWatchdog();
    if (state.nativeScrollSettleTimer !== undefined) {
      globalThis.clearTimeout(state.nativeScrollSettleTimer);
    }
    refs.cancelHistoryRelease();
    refs.drawerCatchupActiveRef.current = false;
    core.checkpoint.savePending(refs.stick.current, refs.freezeRef.current);
    core.tracker.onGestureSettled(
      "unmount",
      core.lastGeometry(),
      refs.stick.current,
      false,
      core.sCtx(),
    );
    refs.nativeScrollActiveRef.current = false;
    refs.renderPausedRef.current = false;
    core.cancelDriftRepin();
    if (refs.viewportBackfillRafRef.current.id !== 0) {
      cancelAnimationFrame(refs.viewportBackfillRafRef.current.id);
      refs.viewportBackfillRafRef.current.id = 0;
    }
  };
}

export function useTranscriptScrollListeners(
  desktopNavigation: boolean,
  refs: TranscriptSharedRefs,
  messageJump?: DesktopMessageJumpRequest,
): void {
  useLayoutEffect(() => bindTranscriptScrollListeners(desktopNavigation, refs), []);
  useEffect(() => {
    const el = refs.parentRef.current;
    if (!desktopNavigation || !messageJump || !el) return;
    const dispatch = (action: string) =>
      el.dispatchEvent(new CustomEvent("cowboy:desktop-transcript-nav", {
        detail: { action, request: messageJump },
      }));
    dispatch("jump-message");
    return () => { dispatch("cancel-message-jump"); };
  }, [desktopNavigation, messageJump]);
}
