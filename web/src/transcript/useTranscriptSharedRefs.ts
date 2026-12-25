import { useRef, useState } from "react";
import { hasPendingSessionReveal } from "../sessionReveal";
import { useSettledState } from "../settledState";
import { getTranscriptViewport } from "../transcriptViewportStore";
import type { Envelope } from "../protocol";
import { releaseFollowedHistory } from "../store";
import {
  columnReverseDistanceFromLatest,
  prependJumpCorrection,
  isTimelineHistoryPrepend,
  createFreezeAnchor,
  scrollTranscriptToOldest,
  type FreezeAnchor,
} from "../transcriptScrollAnchor";
import { transcriptScrollTracker, type ScrollGeometry, type TranscriptScrollContext } from "../transcriptScrollTelemetry";
import { createNativeScrollOwnershipRef } from "./transcriptDetachedExpansion";
import { VIEWPORT_BACKFILL_PAGE_LIMIT } from "./TranscriptTailIndicators";

export interface TranscriptSharedRefsInput {
  sessionId: string;
  pageId: string | undefined;
  timeline: Envelope[];
  managesScrollHistory: boolean;
  seedHistoryWindow: boolean;
  magneticHaptics: boolean;
  restoreAnchorKey: string | null | undefined;
  onScrollableChange: ((scrollable: boolean) => void) | undefined;
}

function useTranscriptCoreRefs(input: TranscriptSharedRefsInput) {
  const {
    sessionId,
    pageId,
    timeline,
    managesScrollHistory,
    seedHistoryWindow,
    magneticHaptics,
    restoreAnchorKey,
    onScrollableChange,
  } = input;
  const parentRef = useRef<HTMLDivElement>(null);
  const [initialHistory] = useState(() => {
    if (!seedHistoryWindow) return null;
    const viewport = getTranscriptViewport(sessionId, "history");
    const windowed =
      !restoreAnchorKey && !hasPendingSessionReveal(sessionId) &&
      typeof ResizeObserver !== "undefined";
    return { sessionId, viewport, windowed };
  });
  const initiallyFollowing = !initialHistory?.windowed || initialHistory.viewport?.following !== false;
  const stick = useRef(initiallyFollowing);
  const [followingLive, setFollowingLive] = useState(initiallyFollowing);
  const [transcriptOverflowing, setTranscriptOverflowing] = useState(false);
  const freezeRef = useRef<FreezeAnchor>(createFreezeAnchor());
  const prependJumpGuardRef = useRef<{
    addedHeight: number; preScrollTop: number; preClientHeight: number; expiresAt: number;
    pageHeights?: number[];
  } | null>(null);
  const lastLayoutGeometryRef = useRef<ScrollGeometry | null>(null);
  const [nativeScrollActiveRef] = useState(createNativeScrollOwnershipRef);
  const viewportRestoreActiveRef = useRef(false);
  const cancelViewportRestoreRef = useRef<() => void>(() => undefined);
  const [maskingViewportRestore, setMaskingViewportRestore] = useState(false);
  const sessionIdRef = useRef(sessionId);
  sessionIdRef.current = sessionId;
  const pageIdRef = useRef(pageId);
  pageIdRef.current = pageId;
  const workingRef = useRef(false);
  const managesScrollHistoryRef = useRef(managesScrollHistory);
  managesScrollHistoryRef.current = managesScrollHistory;
  const magneticHapticsRef = useRef(magneticHaptics);
  magneticHapticsRef.current = magneticHaptics;
  const restoringProjectionMountRef = useRef(Boolean(restoreAnchorKey));
  const onScrollableChangeRef = useRef(onScrollableChange);
  onScrollableChangeRef.current = onScrollableChange;
  const lastScrollableRef = useRef<boolean | null>(null);
  const reportScrollableRef = useRef<(overflowing?: boolean) => void>(() => undefined);
  reportScrollableRef.current = (overflowing): void => {
    const el = parentRef.current;
    if (!el) return;
    const v = overflowing ?? el.scrollHeight > el.clientHeight + 1;
    if (v === lastScrollableRef.current) return;
    lastScrollableRef.current = v;
    if (!initialHistory?.windowed) setTranscriptOverflowing(v);
    onScrollableChangeRef.current?.(v);
  };
  const requestingPrefixRef = useRef(false);
  const committedOldestRef = useRef<number | undefined>(undefined);
  const presentedTimelineRef = useRef(timeline);
  const historyPrependDeferredRef = useRef(false);
  const latestTimelineRef = useRef(timeline);
  latestTimelineRef.current = timeline;
  return {
    parentRef,
    initialHistory,
    stick,
    followingLive,
    setFollowingLive,
    transcriptOverflowing,
    setTranscriptOverflowing,
    freezeRef,
    prependJumpGuardRef,
    lastLayoutGeometryRef,
    nativeScrollActiveRef,
    viewportRestoreActiveRef,
    cancelViewportRestoreRef,
    maskingViewportRestore,
    setMaskingViewportRestore,
    sessionIdRef,
    pageIdRef,
    workingRef,
    managesScrollHistoryRef,
    magneticHapticsRef,
    restoringProjectionMountRef,
    onScrollableChangeRef,
    lastScrollableRef,
    reportScrollableRef,
    requestingPrefixRef,
    committedOldestRef,
    presentedTimelineRef,
    historyPrependDeferredRef,
    latestTimelineRef,
  };
}

function useTranscriptPagingAndRenderRefs() {
  const [renderPausedForScroll, setRenderPausedForScroll] = useState(false);
  const renderPausedRef = useRef(false);
  const drawerCatchupActiveRef = useRef(false);
  const [drawerCatchupStep, setDrawerCatchupStep] = useState(0);
  const startDrawerCatchupRef = useRef<() => void>(() => undefined);
  const rowHeightsRef = useRef<Map<string, number>>(new Map());
  const historyPrefetchArmedRef = useRef(true);
  const viewportHeightRef = useRef<number | null>(null);
  const viewportBackfillRafRef = useRef({ id: 0, fromResize: false });
  const visibleScrollbackBoundaryRafRef = useRef(0);
  const scrollbackBoundaryRef = useRef({ key: "", requested: false, rafKey: "" });
  const scrollbackRetryCountRef = useRef(0);
  const pagingRef = useRef<
    { beforeSeq: number | null; reachedStart: boolean; loadingOlder: boolean } | undefined
  >(undefined);
  const viewportBackfillAllowanceRef = useRef(VIEWPORT_BACKFILL_PAGE_LIMIT);
  const [viewportBackfillPaused, setViewportBackfillPaused] = useSettledState(false);
  const requestOlderPageRef = useRef<(restoreSeek?: boolean) => void>(() => undefined);
  const requestVisibleScrollbackBoundaryRef = useRef<() => void>(() => undefined);
  const requestViewportBackfillRef = useRef<(fromResize: boolean) => void>(() => undefined);
  const pendingOldestRef = useRef<ScrollBehavior | null>(null);
  const expandRecycledRowsRef = useRef<(immediate: boolean) => void>(() => undefined);
  const prepareExplicitFollowRef = useRef<() => void>(() => undefined);
  const historyReleaseTimerRef = useRef<number | undefined>(undefined);
  return {
    renderPausedForScroll,
    setRenderPausedForScroll,
    renderPausedRef,
    drawerCatchupActiveRef,
    drawerCatchupStep,
    setDrawerCatchupStep,
    startDrawerCatchupRef,
    rowHeightsRef,
    historyPrefetchArmedRef,
    viewportHeightRef,
    viewportBackfillRafRef,
    visibleScrollbackBoundaryRafRef,
    scrollbackBoundaryRef,
    scrollbackRetryCountRef,
    pagingRef,
    viewportBackfillAllowanceRef,
    viewportBackfillPaused,
    setViewportBackfillPaused,
    requestOlderPageRef,
    requestVisibleScrollbackBoundaryRef,
    requestViewportBackfillRef,
    pendingOldestRef,
    expandRecycledRowsRef,
    prepareExplicitFollowRef,
    historyReleaseTimerRef,
  };
}

/** A recycled spacer only estimates the oldest offset. Defer the jump
 * until the layout effect sees the committed, fully expanded history. */
export function requestTranscriptOldest(refs: TranscriptSharedRefs, behavior: ScrollBehavior): void {
  refs.prependJumpGuardRef.current = null;
  refs.expandRecycledRowsRef.current(true);
  const el = refs.parentRef.current;
  if (!el) return;
  if (el.querySelector("[data-transcript-recycled-spacer]")) {
    refs.pendingOldestRef.current = behavior;
  } else {
    scrollTranscriptToOldest(el, behavior);
  }
}

export function useTranscriptSharedRefs(input: TranscriptSharedRefsInput) {
  const core = useTranscriptCoreRefs(input);
  const extra = useTranscriptPagingAndRenderRefs();
  const cancelHistoryRelease = (): void => {
    if (extra.historyReleaseTimerRef.current === undefined) return;
    globalThis.clearTimeout(extra.historyReleaseTimerRef.current);
    extra.historyReleaseTimerRef.current = undefined;
  };
  const scheduleHistoryRelease = (): void => {
    cancelHistoryRelease();
    if (!core.managesScrollHistoryRef.current) return;
    extra.historyReleaseTimerRef.current = globalThis.setTimeout(() => {
      extra.historyReleaseTimerRef.current = undefined;
      const el = core.parentRef.current;
      if (
        !core.stick.current ||
        core.nativeScrollActiveRef.current ||
        !el ||
        columnReverseDistanceFromLatest(el.scrollTop) > 1 ||
        el.scrollHeight <= el.clientHeight + 1
      ) {
        return;
      }
      releaseFollowedHistory(core.sessionIdRef.current);
    }, 750);
  };
  return {
    ...core,
    ...extra,
    cancelHistoryRelease,
    scheduleHistoryRelease,
  };
}

export type TranscriptSharedRefs = ReturnType<typeof useTranscriptSharedRefs>;

export type PrependJumpRefs = Pick<TranscriptSharedRefs,
  "parentRef" | "stick" | "viewportRestoreActiveRef" | "freezeRef" |
  "prependJumpGuardRef" | "lastLayoutGeometryRef">;

function recoverPrependJump(
  el: HTMLElement, refs: PrependJumpRefs, geom: ScrollGeometry,
  addedHeight: number, correctedTop: number, ctx: TranscriptScrollContext, phase: "layout" | "scroll",
): void {
  refs.freezeRef.current.self = true;
  const maxScroll = Math.max(0, geom.scrollHeight - geom.clientHeight);
  el.scrollTop = Math.max(-maxScroll, Math.min(maxScroll, correctedTop));
  transcriptScrollTracker(el).onPrependJumpRecovered(phase, geom.scrollTop, el.scrollTop, addedHeight, ctx);
}

export function checkLayoutPrepend(
  refs: PrependJumpRefs,
  previous: readonly Envelope[],
  next: readonly Envelope[],
  ctx: TranscriptScrollContext,
): boolean {
  const el = refs.parentRef.current;
  if (!el) return false;
  if (refs.stick.current || refs.viewportRestoreActiveRef.current) {
    refs.prependJumpGuardRef.current = null;
    refs.lastLayoutGeometryRef.current = null;
    return false;
  }
  if (!isTimelineHistoryPrepend(previous, next)) return false;
  const prev = refs.lastLayoutGeometryRef.current;
  const geom = {
    scrollTop: el.scrollTop,
    scrollHeight: el.scrollHeight,
    clientHeight: el.clientHeight,
  };
  if (prev) {
    const addedHeight = geom.scrollHeight - prev.scrollHeight;
    if (addedHeight > 1) {
      const now = performance.now();
      const pending = refs.prependJumpGuardRef.current;
      const pages =
        pending && pending.expiresAt >= now
          ? [...(pending.pageHeights ?? [pending.addedHeight]), addedHeight]
          : [addedHeight];
      refs.prependJumpGuardRef.current = {
        addedHeight: pages.reduce((sum, height) => sum + height, 0),
        pageHeights: pages,
        preScrollTop: prev.scrollTop,
        preClientHeight: prev.clientHeight,
        expiresAt: now + 500,
      };
      recoverPendingPrepend(el, refs, prev, geom, ctx, "layout");
    }
  }
  refs.lastLayoutGeometryRef.current = { ...geom, scrollTop: el.scrollTop };
  return true;
}

// Pages can commit before WebKit delivers the previous layout's scroll event.
// Check both the accumulated extent and individual pending pages; consuming
// one correction must not discard the following page's guard.
export function recoverPendingPrepend(
  el: HTMLElement, refs: PrependJumpRefs, previous: ScrollGeometry, geom: ScrollGeometry,
  ctx: TranscriptScrollContext, phase: "layout" | "scroll",
): boolean {
  const guard = refs.prependJumpGuardRef.current;
  if (!guard) return false;
  const pages = guard.pageHeights ?? [guard.addedHeight];
  const clientHeightDelta = geom.clientHeight - guard.preClientHeight;
  const jumpSize = Math.abs(geom.scrollTop - previous.scrollTop);
  // A 100px page can also match a 150px aggregate within tolerance. Choose
  // the closest extent, including a coalesced prefix of several pages.
  const candidates = pages.map((height, index) => ({ height, start: index, count: 1 }));
  let prefix = pages[0] ?? 0;
  for (let index = 1; index < pages.length; index++) {
    prefix += pages[index]!;
    candidates.push({ height: prefix, start: 0, count: index + 1 });
  }
  const error = (height: number) => Math.abs(jumpSize - Math.max(0, height - clientHeightDelta));
  candidates.sort((a, b) => error(a.height) - error(b.height));
  // A reader can deliberately reach zero too. For delayed reset recovery,
  // require the same pre-layout position rather than undoing a swipe.
  if (phase === "scroll" && Math.abs(geom.scrollTop) <= 0.5 &&
      Math.abs(previous.scrollTop - guard.preScrollTop) > 1) return false;
  for (const { height, start, count } of candidates) {
    const corrected = prependJumpCorrection(previous.scrollTop, geom.scrollTop, height, clientHeightDelta, phase === "layout");
    if (corrected === null) continue;
    const remaining = pages.filter((_, index) => index < start || index >= start + count);
    refs.prependJumpGuardRef.current = remaining.length ? {
      ...guard, addedHeight: remaining.reduce((sum, value) => sum + value, 0), pageHeights: remaining,
      preScrollTop: corrected, preClientHeight: geom.clientHeight,
    } : null;
    recoverPrependJump(el, refs, geom, height, corrected, ctx, phase);
    return true;
  }
  return false;
}
