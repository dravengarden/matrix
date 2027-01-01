import type React from "react";
import type { PerformanceMonitor, PerformanceSurface } from "../services/performanceMonitor";
import { canonicalTimeline, loadOlder, loadPreviousQuestionPage } from "../store";
import {
  applyScrollbackReplacement,
  columnReverseDistanceFromLatest,
} from "../transcriptScrollAnchor";
import {
  trackAnchorRestore,
  transcriptScrollTracker,
  waitForScrollbackMount,
} from "../transcriptScrollTelemetry";
import {
  columnReverseVisualFirstRowIndex,
  scrollbackFillRemaining,
  scrollbackReplacementFromTop,
  shouldAllowTranscriptViewportBackfill,
  shouldBackfillTranscriptViewport,
  shouldContinueScrollbackFill,
  shouldRecoverUnrenderableHistory,
  visibleTranscriptTopGap,
} from "../transcriptViewport";
import {
  SCROLLBACK_FILL_MINIMUM_ROWS,
  SCROLLBACK_FILL_PAGE_LIMIT,
  SCROLLBACK_FILL_SETTLE_MS,
  SCROLLBACK_IDLE_BOUNDARY_HEIGHT,
  VIEWPORT_BACKFILL_SETTLE_MS,
} from "./TranscriptTailIndicators";
import type { TranscriptSharedRefs } from "./useTranscriptSharedRefs";

/** Off-screen prefetch keeps the quiet boundary geometry until rows arrive. */
export function scrollbackRequestHeight(el: HTMLElement, active = false): number {
  if (active) return SCROLLBACK_IDLE_BOUNDARY_HEIGHT;
  const fromTop = el.scrollHeight - el.clientHeight - columnReverseDistanceFromLatest(el.scrollTop);
  if (fromTop > el.clientHeight) {
    const boundary = el.querySelector<HTMLElement>("[data-transcript-scrollback-fill]");
    const viewport = el.getBoundingClientRect();
    const bounds = boundary?.getBoundingClientRect();
    if (!bounds || bounds.bottom <= viewport.top || bounds.top >= viewport.bottom)
      return SCROLLBACK_IDLE_BOUNDARY_HEIGHT;
  }
  return Math.min(240, Math.max(144, el.clientHeight * 0.24));
}

export interface SessionPagingSnapshot {
  beforeSeq: number | null;
  reachedStart: boolean;
  loadingOlder: boolean;
}

type SessionPaging = SessionPagingSnapshot | undefined;

export interface ScrollbackRunArgs {
  el: HTMLDivElement;
  run: number;
  targetHeight: number;
  baseScrollHeight: number;
  baseRowCount: number;
  refs: TranscriptSharedRefs;
  performance: { monitor: PerformanceMonitor; surface: PerformanceSurface } | null;
  pagingRef: React.RefObject<SessionPaging>;
  scrollbackFillRunRef: React.MutableRefObject<number>;
  scrollbackFillActiveRef: React.MutableRefObject<boolean>;
  scrollbackRetryCountRef: React.MutableRefObject<number>;
  scrollbackRetryTimerRef: React.MutableRefObject<number | null>;
  setScrollbackFailed: React.Dispatch<React.SetStateAction<boolean>>;
  setScrollbackLoading: React.Dispatch<React.SetStateAction<boolean>>;
  setScrollbackFillHeight: React.Dispatch<React.SetStateAction<number>>;
}

type ScrollbackPageOutcome = "completed" | "failed" | "cancelled" | "timeout";

async function loadScrollbackPage(
  args: ScrollbackRunArgs,
  stillCurrent: () => boolean,
): Promise<ScrollbackPageOutcome> {
  const { el, refs, performance, scrollbackRetryCountRef } = args;
  const started = globalThis.performance.now();
  let held = 0;
  let pausedAt: number | undefined;
  const deferred = () => {
    const paused = refs.nativeScrollActiveRef.current && refs.historyPrependDeferredRef.current;
    if (paused) pausedAt ??= globalThis.performance.now();
    else if (pausedAt !== undefined) {
      held += globalThis.performance.now() - pausedAt;
      pausedAt = undefined;
    }
    return paused;
  };
  const handle = performance?.monitor.begin("transcript.scrollback", performance.surface);
  let outcome: ScrollbackPageOutcome = "failed";
  try {
    refs.requestingPrefixRef.current = true;
    const progressed = await loadOlder(refs.sessionIdRef.current);
    if (stillCurrent() && progressed) {
      scrollbackRetryCountRef.current = 0;
      if (handle) performance?.monitor.mark(handle, "scrollback_page_applied");
      const oldest = canonicalTimeline(refs.sessionIdRef.current)?.[0]?.seq;
      const mounted = await waitForScrollbackMount(el, 0, 0, stillCurrent, deferred, () =>
        oldest === undefined || (refs.committedOldestRef.current ?? Infinity) <= oldest);
      outcome = mounted ? "completed" : "timeout";
    }
    if (!stillCurrent()) outcome = "cancelled";
    return outcome;
  } finally {
    refs.requestingPrefixRef.current = false;
    if (handle) performance?.monitor.end(handle, outcome,
      held ? globalThis.performance.now() - started - held : undefined);
  }
}

function handleScrollbackNoProgress(args: ScrollbackRunArgs): void {
  const {
    el,
    refs,
    pagingRef,
    scrollbackRetryCountRef,
    scrollbackRetryTimerRef,
    setScrollbackFailed,
  } = args;
  const { parentRef, sessionIdRef, requestOlderPageRef } = refs;
  const currentPaging = pagingRef.current;
  if (
    currentPaging &&
    !currentPaging.reachedStart &&
    currentPaging.beforeSeq !== null &&
    scrollbackRetryCountRef.current < 1
  ) {
    scrollbackRetryCountRef.current += 1;
    scrollbackRetryTimerRef.current = globalThis.setTimeout(() => {
      scrollbackRetryTimerRef.current = null;
      const currentEl = parentRef.current;
      if (!currentEl) return;
      const fromBottom = columnReverseDistanceFromLatest(currentEl.scrollTop);
      const fromTop = currentEl.scrollHeight - currentEl.clientHeight - fromBottom;
      if (fromTop <= currentEl.clientHeight * 3) {
        requestOlderPageRef.current();
      }
    }, 700);
  } else if (currentPaging && !currentPaging.reachedStart) {
    setScrollbackFailed(true);
    transcriptScrollTracker(el).onScrollback(sessionIdRef.current, "failed", {
      beforeSeq: currentPaging.beforeSeq,
      scrollHeight: el.scrollHeight,
      clientHeight: el.clientHeight,
      fromBottom: columnReverseDistanceFromLatest(el.scrollTop),
    });
  }
}

export function shouldChainSparseScrollbackPage(
  continuing: boolean, loadedRows: number, remaining: number, page: number,
): boolean {
  return continuing && loadedRows < SCROLLBACK_FILL_MINIMUM_ROWS && remaining > 0 &&
    page + 1 < SCROLLBACK_FILL_PAGE_LIMIT;
}

export async function runScrollbackFillLoop(
  args: ScrollbackRunArgs,
  loadPage = loadScrollbackPage,
): Promise<void> {
  const {
    el,
    run,
    targetHeight,
    baseScrollHeight,
    baseRowCount,
    refs,
    pagingRef,
    scrollbackFillRunRef,
    scrollbackFillActiveRef,
    setScrollbackLoading,
    setScrollbackFillHeight,
  } = args;
  const {
    parentRef,
    sessionIdRef,
    managesScrollHistoryRef,
    workingRef,
    nativeScrollActiveRef,
    stick,
    freezeRef,
  } = refs;
  const stillCurrent = () => scrollbackFillRunRef.current === run && parentRef.current === el;
  let mountedContent = false;
  try {
    // Give React/WebKit one paint with the promoted boundary before the
    // first network request can resolve and prepend rows.
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    if (!stillCurrent()) return;
    for (let page = 0; page < SCROLLBACK_FILL_PAGE_LIMIT; page += 1) {
      const outcome = await loadPage(args, stillCurrent);
      if (outcome === "cancelled" || !stillCurrent()) return;
      if (outcome === "failed") {
        handleScrollbackNoProgress(args);
        break;
      }
      mountedContent ||= outcome === "completed";
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
      if (!stillCurrent()) return;
      const band = el.querySelector<HTMLElement>("[data-transcript-scrollback-fill]")?.getBoundingClientRect();
      const bandHeight = band?.height ?? 0;
      const remaining = scrollbackFillRemaining({
        targetHeight,
        baseScrollHeight,
        currentScrollHeight: el.scrollHeight,
        skeletonHeight: bandHeight,
      });
      // Real rows consume the visible placeholder from its lower edge. A
      // remaining cursor keeps the next quiet skeleton group at page head.
      if (!nativeScrollActiveRef.current && targetHeight > SCROLLBACK_IDLE_BOUNDARY_HEIGHT && band) {
        const viewport = el.getBoundingClientRect();
        if (band.bottom > viewport.top && band.top < viewport.bottom) {
          setScrollbackFillHeight(Math.max(SCROLLBACK_IDLE_BOUNDARY_HEIGHT, remaining));
        }
      }
      const currentPaging = pagingRef.current;
      const loadedRows = Math.max(
        0,
        el.querySelectorAll<HTMLElement>("[data-key]").length - baseRowCount,
      );
      const fromBottom = columnReverseDistanceFromLatest(el.scrollTop);
      const fromTop = el.scrollHeight - el.clientHeight - fromBottom;
      // An opening only fills the viewport. Reader-initiated scrolling
      // still gets the normal reserve in the direction of travel.
      if (stick.current && fromTop >= bandHeight) break;
      const continuing = currentPaging && shouldContinueScrollbackFill({
          remaining,
          loadedRows,
          minimumRows: SCROLLBACK_FILL_MINIMUM_ROWS,
          fromTop,
          viewportHeight: el.clientHeight,
          reachedStart: currentPaging.reachedStart,
          // `loadOlder` has completed canonically; React may not have
          // published that synchronous store update into this ref yet.
          // Treating its stale `loadingOlder` bit as authoritative would
          // stop sparse-page filling after the first request.
          loadingOlder: false,
          beforeSeq: currentPaging.beforeSeq,
        });
      if (outcome === "completed" && continuing &&
        (fromTop < el.clientHeight * 3 || shouldChainSparseScrollbackPage(true, loadedRows, remaining, page))) continue;
      await new Promise<void>((resolve) => {
        globalThis.setTimeout(() => requestAnimationFrame(() => resolve()), SCROLLBACK_FILL_SETTLE_MS);
      });
      if (!stillCurrent() || !continuing) break;
    }
  } finally {
    // The loading band may have been promoted before the gesture started.
    // Keep its extent until settle instead of shrinking it under momentum.
    while (stillCurrent() && nativeScrollActiveRef.current && targetHeight > SCROLLBACK_IDLE_BOUNDARY_HEIGHT) {
      await new Promise<void>((resolve) => globalThis.setTimeout(resolve, 32));
    }
    if (scrollbackFillRunRef.current === run) {
      scrollbackFillActiveRef.current = false;
      setScrollbackLoading(false);
      setScrollbackFillHeight(SCROLLBACK_IDLE_BOUNDARY_HEIGHT);
      // State above changes the active placeholder into the quiet boundary
      // for the *next* page. Wait until that exact geometry is painted,
      // then move only a reader who is still inside the boundary past it.
      // This is the missing replacement hand-off: fetched rows take the
      // old skeleton's place while the next skeleton remains just above.
      if (mountedContent && stillCurrent()) {
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            if (
              !stillCurrent() ||
              nativeScrollActiveRef.current ||
              stick.current ||
              !parentRef.current
            )
              return;
            const sc = parentRef.current,
              top0 = sc.scrollTop;
            applyScrollbackReplacement(sc, freezeRef.current, scrollbackReplacementFromTop);
            trackAnchorRestore(sc, "scrollback_replace", freezeRef.current.key !== null, top0, {
              sessionId: sessionIdRef.current,
              mode: managesScrollHistoryRef.current ? "history" : "page",
              working: workingRef.current,
              windowLive: false,
              itemsCount: 0,
            });
          }),
        );
      }
    }
  }
}

export interface ViewportBackfillFrameArgs {
  desktopNavigation: boolean;
  fromResize: boolean;
  refs: TranscriptSharedRefs;
  renderableItemCountRef: React.RefObject<number>;
  timelineEventCountRef: React.RefObject<number>;
  semanticRecoveryCursorRef: React.MutableRefObject<number | null>;
  viewportBackfillCursorRef: React.MutableRefObject<number | null>;
  viewportBackfillSettlingRef: React.MutableRefObject<boolean>;
  viewportBackfillSettleTimerRef: React.MutableRefObject<number | null>;
  setBackfillingViewport: React.Dispatch<React.SetStateAction<boolean>>;
  setScrollbackFailed: React.Dispatch<React.SetStateAction<boolean>>;
}

function triggerViewportBackfillLoad(
  args: ViewportBackfillFrameArgs,
  currentSessionId: string,
  requestedCursor: number | null,
): void {
  const {
    refs,
    viewportBackfillCursorRef,
    viewportBackfillSettlingRef,
    viewportBackfillSettleTimerRef,
  } = args;
  const { sessionIdRef, viewportBackfillAllowanceRef, requestViewportBackfillRef } = refs;
  viewportBackfillAllowanceRef.current -= 1;
  viewportBackfillSettlingRef.current = true;
  viewportBackfillCursorRef.current = requestedCursor;
  void loadOlder(currentSessionId).finally(() => {
    if (
      sessionIdRef.current === currentSessionId &&
      viewportBackfillCursorRef.current === requestedCursor
    ) {
      viewportBackfillCursorRef.current = null;
      if (viewportBackfillSettleTimerRef.current !== null) {
        globalThis.clearTimeout(viewportBackfillSettleTimerRef.current);
      }
      viewportBackfillSettleTimerRef.current = globalThis.setTimeout(() => {
        viewportBackfillSettleTimerRef.current = null;
        viewportBackfillSettlingRef.current = false;
        requestViewportBackfillRef.current(false);
      }, VIEWPORT_BACKFILL_SETTLE_MS);
    }
  });
}

export function evaluateViewportBackfillFrame(args: ViewportBackfillFrameArgs): void {
  const {
    desktopNavigation,
    fromResize,
    refs,
    renderableItemCountRef,
    timelineEventCountRef,
    semanticRecoveryCursorRef,
    viewportBackfillCursorRef,
    viewportBackfillSettlingRef,
    setBackfillingViewport,
    setScrollbackFailed,
  } = args;
  const {
    parentRef,
    sessionIdRef,
    pagingRef,
    managesScrollHistoryRef,
    stick,
    viewportRestoreActiveRef,
    viewportHeightRef,
    viewportBackfillAllowanceRef,
    setViewportBackfillPaused,
    requestViewportBackfillRef,
  } = refs;
  const el = parentRef.current;
  const currentPaging = pagingRef.current;
  const currentSessionId = sessionIdRef.current;
  if (!el || !currentPaging) {
    setBackfillingViewport(false);
    return;
  }
  // A bounded tail can consist entirely of output deltas whose original
  // tool_call is much older. Walking 64 raw rows at a time is both slow and
  // incapable of producing UI until that parent finally arrives. Jump to
  // the indexed previous question page instead; the server bounds it at
  // TurnEnd, so background terminal output cannot make this recovery
  // response grow forever.
  if (
    shouldRecoverUnrenderableHistory({
      managed: managesScrollHistoryRef.current,
      itemCount: renderableItemCountRef.current,
      timelineEventCount: timelineEventCountRef.current,
      reachedStart: currentPaging.reachedStart,
      loadingOlder: currentPaging.loadingOlder,
      beforeSeq: currentPaging.beforeSeq,
    })
  ) {
    const cursor = currentPaging.beforeSeq;
    if (semanticRecoveryCursorRef.current === cursor) {
      setBackfillingViewport(false);
      return;
    }
    semanticRecoveryCursorRef.current = cursor;
    setBackfillingViewport(true);
    // An unpainted answer needs its contiguous prefix. A question lookup
    // can skip a turn or scan the whole conversation to build its index.
    const first = canonicalTimeline(currentSessionId)?.[0];
    const read = first?.kind === "update" && first.update.sessionUpdate === "agent_message_chunk"
      ? loadOlder(currentSessionId) : loadPreviousQuestionPage(currentSessionId);
    void read
      .then((progressed) => {
        if (!progressed && sessionIdRef.current === currentSessionId) setScrollbackFailed(true);
      })
      .finally(() => {
        requestViewportBackfillRef.current(false);
      });
    return;
  }
  const automaticBackfillAllowed = shouldAllowTranscriptViewportBackfill({
    following: stick.current,
    restoring: viewportRestoreActiveRef.current,
  });
  if (
    !automaticBackfillAllowed ||
    currentPaging.reachedStart ||
    currentPaging.beforeSeq === null ||
    // The live window owns this space and can replace it with local rows.
    // Re-measure after those rows mount before requesting a network page.
    el.querySelector("[data-transcript-recycled-spacer]") !== null ||
    (desktopNavigation && fromResize)
  ) {
    setBackfillingViewport(false);
    setViewportBackfillPaused(false);
    return;
  }
  if (viewportHeightRef.current === null) {
    viewportHeightRef.current = el.clientHeight;
  }
  const loadingFill = el.querySelector<HTMLElement>("[data-transcript-loading-fill]");
  const loadingFillHeight = loadingFill?.getBoundingClientRect().height ?? null;
  const contentRows = el.querySelectorAll<HTMLElement>("[data-key]");
  const visualFirstRowIndex = columnReverseVisualFirstRowIndex(contentRows.length);
  const firstContent = visualFirstRowIndex === null ? null : contentRows.item(visualFirstRowIndex);
  const visibleTopGap = visibleTranscriptTopGap({
    viewportTop: el.getBoundingClientRect().top,
    paddingTop: Number.parseFloat(globalThis.getComputedStyle(el).paddingTop) || 0,
    firstContentTop: firstContent?.getBoundingClientRect().top ?? null,
  });
  const hasVisibleGap = shouldBackfillTranscriptViewport({
    managed: managesScrollHistoryRef.current,
    allowed: automaticBackfillAllowed,
    desktop: desktopNavigation,
    fromResize,
    reachedStart: currentPaging.reachedStart,
    loadingOlder: false,
    beforeSeq: currentPaging.beforeSeq,
    scrollHeight: el.scrollHeight,
    clientHeight: el.clientHeight,
    loadingFillHeight,
    visibleTopGap,
  });
  const needsOlderPage = shouldBackfillTranscriptViewport({
    managed: managesScrollHistoryRef.current,
    allowed:
      automaticBackfillAllowed &&
      viewportBackfillAllowanceRef.current > 0 &&
      !viewportBackfillSettlingRef.current,
    desktop: desktopNavigation,
    fromResize,
    reachedStart: currentPaging.reachedStart,
    loadingOlder: currentPaging.loadingOlder,
    beforeSeq: currentPaging.beforeSeq,
    scrollHeight: el.scrollHeight,
    clientHeight: el.clientHeight,
    loadingFillHeight,
    visibleTopGap,
  });
  const requestOwned =
    viewportBackfillCursorRef.current !== null ||
    currentPaging.loadingOlder ||
    viewportBackfillSettlingRef.current;
  setBackfillingViewport(hasVisibleGap);
  setViewportBackfillPaused(
    hasVisibleGap && !requestOwned && viewportBackfillAllowanceRef.current <= 0,
  );
  if (needsOlderPage && currentPaging.beforeSeq !== viewportBackfillCursorRef.current) {
    triggerViewportBackfillLoad(args, currentSessionId, currentPaging.beforeSeq);
  }
}
