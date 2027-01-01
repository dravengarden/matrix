import { idleHistoryReserve } from "../store/readAhead";
import { createIncrementalRowObserver } from "./incrementalRowObserver";
import { useContext, useEffect, useLayoutEffect, useMemo, useRef } from "react";
import type React from "react";
import type { RenderItem } from "../derive";
import type { Envelope } from "../protocol";
import { useServices } from "../services";
import { useSettledState } from "../settledState";
import { SurfaceContext } from "../surface/SurfaceProfile";
import { loadOlder, useStoreSelector } from "../store";
import { shouldPaintTranscriptLifecycle } from "../transcriptLoadingPresentation";
import { columnReverseDistanceFromLatest, pinTranscriptToLatest } from "../transcriptScrollAnchor";
import { transcriptScrollTracker } from "../transcriptScrollTelemetry";
import {
  countVisibleTranscriptItems,
  isVisibleScrollbackBoundaryTerminal,
  scrollbackBoundaryRequestKey,
  shouldPrefetchVisibleScrollbackBoundary,
} from "../transcriptViewport";
import {
  VIEWPORT_BACKFILL_PAGE_LIMIT,
  VISIBLE_SCROLLBACK_SETTLE_FRAME_LIMIT,
} from "./TranscriptTailIndicators";
import {
  evaluateViewportBackfillFrame,
  runScrollbackFillLoop,
  scrollbackRequestHeight,
  type ScrollbackRunArgs,
  type SessionPagingSnapshot,
} from "./transcriptHistoryHelpers";
import type { TranscriptSharedRefs } from "./useTranscriptSharedRefs";

type SessionPaging = SessionPagingSnapshot | undefined;

function useSessionPaging(sessionId: string): SessionPaging {
  return useStoreSelector((snapshot) => snapshot.pagination.get(sessionId));
}

function useVisibleScrollbackBoundary(args: {
  sessionId: string;
  itemsLength: number;
  mountedRowKeys: string;
  paging: SessionPaging;
  scrollbackLoading: boolean;
  viewportBackfillCursorRef: React.MutableRefObject<number | null>;
  scrollbackFillActiveRef: React.MutableRefObject<boolean>;
  refs: TranscriptSharedRefs;
}): void {
  const {
    sessionId,
    itemsLength,
    mountedRowKeys,
    paging,
    scrollbackLoading,
    viewportBackfillCursorRef,
    scrollbackFillActiveRef,
    refs,
  } = args;
  const {
    parentRef,
    stick,
    freezeRef,
    pagingRef,
    managesScrollHistoryRef,
    viewportRestoreActiveRef,
    visibleScrollbackBoundaryRafRef,
    scrollbackBoundaryRef,
    requestOlderPageRef,
    requestVisibleScrollbackBoundaryRef,
  } = refs;
  requestVisibleScrollbackBoundaryRef.current = (): void => {
    const requestedKey = scrollbackBoundaryRef.current.key;
    if (visibleScrollbackBoundaryRafRef.current !== 0) {
      if (scrollbackBoundaryRef.current.rafKey === requestedKey) return;
      cancelAnimationFrame(visibleScrollbackBoundaryRafRef.current);
      visibleScrollbackBoundaryRafRef.current = 0;
    }
    scrollbackBoundaryRef.current.rafKey = requestedKey;
    let attempts = 0;
    const measure = (): void => {
      visibleScrollbackBoundaryRafRef.current = 0;
      if (requestedKey !== scrollbackBoundaryRef.current.key) {
        requestVisibleScrollbackBoundaryRef.current();
        return;
      }
      const el = parentRef.current;
      const currentPaging = pagingRef.current;
      const boundary = el?.querySelector<HTMLElement>("[data-transcript-scrollback-fill]");
      if (el && currentPaging && boundary) {
        if (
          stick.current &&
          !refs.nativeScrollActiveRef.current &&
          el.scrollHeight > el.clientHeight + 1 &&
          columnReverseDistanceFromLatest(el.scrollTop) > 1
        ) {
          pinTranscriptToLatest(el, freezeRef.current);
          return;
        }
        if (stick.current && el.querySelector("[data-transcript-recycled-spacer]")) return;
        const viewportRect = el.getBoundingClientRect();
        const boundaryRect = boundary.getBoundingClientRect();
        if (
          shouldPrefetchVisibleScrollbackBoundary({
            managed: managesScrollHistoryRef.current,
            restoring: viewportRestoreActiveRef.current,
            requested: scrollbackBoundaryRef.current.requested,
            busy:
              scrollbackFillActiveRef.current ||
              viewportBackfillCursorRef.current !== null ||
              currentPaging.loadingOlder,
            reachedStart: currentPaging.reachedStart,
            beforeSeq: currentPaging.beforeSeq,
            // Fill visible space first. Only an upward reader needs the
            // larger lead immediately. A stationary reader can wait for idle.
            viewportTop: viewportRect.top - (stick.current || refs.workingRef.current ? 0 : 3 * el.clientHeight),
            viewportBottom: viewportRect.bottom,
            boundaryTop: boundaryRect.top,
            boundaryBottom: boundaryRect.bottom,
          })
        ) {
          scrollbackBoundaryRef.current.requested = true;
          requestOlderPageRef.current();
          return;
        }
      }
      const terminal = isVisibleScrollbackBoundaryTerminal({
        managed: managesScrollHistoryRef.current,
        requested: scrollbackBoundaryRef.current.requested,
        fillActive: scrollbackFillActiveRef.current,
        loadingOlder: currentPaging?.loadingOlder,
        reachedStart: currentPaging?.reachedStart,
        beforeSeq: currentPaging?.beforeSeq,
      });
      attempts += 1;
      if (!terminal && attempts < VISIBLE_SCROLLBACK_SETTLE_FRAME_LIMIT) {
        visibleScrollbackBoundaryRafRef.current = requestAnimationFrame(measure);
      }
    };
    visibleScrollbackBoundaryRafRef.current = requestAnimationFrame(measure);
  };
  useLayoutEffect(() => {
    requestVisibleScrollbackBoundaryRef.current();
  }, [
    itemsLength,
    mountedRowKeys,
    paging?.beforeSeq,
    paging?.loadingOlder,
    paging?.reachedStart,
    scrollbackLoading,
    sessionId,
  ]);
  useEffect(() => {
    if (!itemsLength || !paging || paging.loadingOlder || paging.reachedStart || scrollbackLoading) return;
    let timer: ReturnType<typeof setTimeout>;
    const reserve = () => {
      const el = parentRef.current;
      if (!el || !stick.current || !managesScrollHistoryRef.current || refs.workingRef.current ||
          viewportRestoreActiveRef.current || el.querySelector("[data-transcript-recycled-spacer]")) return;
      const band = el.querySelector<HTMLElement>("[data-transcript-scrollback-fill]");
      if (!band) return;
      const gap = el.getBoundingClientRect().top - band.getBoundingClientRect().bottom;
      if (gap < 0 || gap >= 3 * el.clientHeight) return;
      const screens = idleHistoryReserve(sessionId);
      if (!screens) timer = setTimeout(reserve, 1500);
      else if (gap < screens * el.clientHeight) void loadOlder(sessionId);
    };
    timer = setTimeout(reserve, 2000);
    return () => clearTimeout(timer);
  }, [sessionId, paging, itemsLength, scrollbackLoading, parentRef, stick, refs, viewportRestoreActiveRef, managesScrollHistoryRef]);
  useEffect(() => {
    return () => {
      if (visibleScrollbackBoundaryRafRef.current !== 0) {
        cancelAnimationFrame(visibleScrollbackBoundaryRafRef.current);
        visibleScrollbackBoundaryRafRef.current = 0;
      }
    };
  }, []);
}

function createOlderPageRequester(args: {
  refs: TranscriptSharedRefs;
  performance: ScrollbackRunArgs["performance"];
  pagingRef: React.RefObject<SessionPaging>;
  scrollbackFillRunRef: React.MutableRefObject<number>;
  scrollbackFillActiveRef: React.MutableRefObject<boolean>;
  scrollbackRetryCountRef: React.MutableRefObject<number>;
  scrollbackRetryTimerRef: React.MutableRefObject<number | null>;
  setScrollbackFailed: React.Dispatch<React.SetStateAction<boolean>>;
  setScrollbackLoading: React.Dispatch<React.SetStateAction<boolean>>;
  setScrollbackFillHeight: React.Dispatch<React.SetStateAction<number>>;
}): (restoreSeek?: boolean) => void {
  const {
    refs,
    performance,
    pagingRef,
    scrollbackFillRunRef,
    scrollbackFillActiveRef,
    scrollbackRetryCountRef,
    scrollbackRetryTimerRef,
    setScrollbackFailed,
    setScrollbackLoading,
    setScrollbackFillHeight,
  } = args;
  const { parentRef, managesScrollHistoryRef, sessionIdRef } = refs;
  return (restoreSeek) => {
    const el = parentRef.current;
    const paging = pagingRef.current;
    if (
      !managesScrollHistoryRef.current ||
      !el ||
      scrollbackFillActiveRef.current ||
      !paging ||
      paging.reachedStart ||
      paging.beforeSeq === null
    ) return;
    refs.scrollbackBoundaryRef.current.requested = true;
    if (restoreSeek) {
      // One cursor, one network page. The ordinary visible boundary fill
      // chains sparse pages and replaces skeleton geometry; neither belongs
      // in a bounded, masked anchor seek.
      const run = ++scrollbackFillRunRef.current;
      scrollbackFillActiveRef.current = true;
      void loadOlder(sessionIdRef.current).finally(() => {
        if (scrollbackFillRunRef.current === run) scrollbackFillActiveRef.current = false;
      });
      return;
    }
    const run = ++scrollbackFillRunRef.current;
    scrollbackFillActiveRef.current = true;
    setScrollbackFailed(false);
    const targetHeight = scrollbackRequestHeight(el, refs.nativeScrollActiveRef.current);
    const idleBandHeight =
      el.querySelector<HTMLElement>("[data-transcript-scrollback-fill]")?.getBoundingClientRect()
        .height ?? 0;
    const baseScrollHeight = Math.max(0, el.scrollHeight - idleBandHeight);
    const baseRowCount = el.querySelectorAll<HTMLElement>("[data-key]").length;
    setScrollbackLoading(true);
    setScrollbackFillHeight(targetHeight);
    transcriptScrollTracker(el).onScrollback(sessionIdRef.current, "start", {
      beforeSeq: pagingRef.current?.beforeSeq ?? null,
      scrollHeight: el.scrollHeight,
      clientHeight: el.clientHeight,
      fromBottom: columnReverseDistanceFromLatest(el.scrollTop),
    });
    void runScrollbackFillLoop({
      el,
      run,
      targetHeight,
      baseScrollHeight,
      baseRowCount,
      refs,
      performance,
      pagingRef,
      scrollbackFillRunRef,
      scrollbackFillActiveRef,
      scrollbackRetryCountRef,
      scrollbackRetryTimerRef,
      setScrollbackFailed,
      setScrollbackLoading,
      setScrollbackFillHeight,
    });
  };
}

function useHistoryPagingSessionReset(args: {
  sessionId: string;
  refs: TranscriptSharedRefs;
  viewportBackfillCursorRef: React.MutableRefObject<number | null>;
  viewportBackfillSettlingRef: React.MutableRefObject<boolean>;
  viewportBackfillSettleTimerRef: React.MutableRefObject<number | null>;
  semanticRecoveryCursorRef: React.MutableRefObject<number | null>;
  scrollbackRetryCountRef: React.MutableRefObject<number>;
  scrollbackRetryTimerRef: React.MutableRefObject<number | null>;
  scrollbackFillRunRef: React.MutableRefObject<number>;
  scrollbackFillActiveRef: React.MutableRefObject<boolean>;
  setBackfillingViewport: React.Dispatch<React.SetStateAction<boolean>>;
  setScrollbackLoading: React.Dispatch<React.SetStateAction<boolean>>;
  setScrollbackFailed: React.Dispatch<React.SetStateAction<boolean>>;
  setScrollbackFillHeight: React.Dispatch<React.SetStateAction<number>>;
  setShowHistoryLoadingFill: React.Dispatch<React.SetStateAction<boolean>>;
}): void {
  const {
    sessionId,
    refs,
    viewportBackfillCursorRef,
    viewportBackfillSettlingRef,
    viewportBackfillSettleTimerRef,
    semanticRecoveryCursorRef,
    scrollbackRetryCountRef,
    scrollbackRetryTimerRef,
    scrollbackFillRunRef,
    scrollbackFillActiveRef,
    setBackfillingViewport,
    setScrollbackLoading,
    setScrollbackFailed,
    setScrollbackFillHeight,
    setShowHistoryLoadingFill,
  } = args;
  const {
    rowHeightsRef,
    viewportHeightRef,
    historyPrefetchArmedRef,
    viewportBackfillRafRef,
    visibleScrollbackBoundaryRafRef,
    scrollbackBoundaryRef,
    viewportBackfillAllowanceRef,
    setViewportBackfillPaused,
    requestViewportBackfillRef,
  } = refs;
  useEffect(() => {
    rowHeightsRef.current.clear();
    setBackfillingViewport(false);
    setScrollbackLoading(false);
    setScrollbackFailed(false);
    setScrollbackFillHeight(0);
    setShowHistoryLoadingFill(false);
    setViewportBackfillPaused(false);
    viewportBackfillCursorRef.current = null;
    viewportBackfillSettlingRef.current = false;
    semanticRecoveryCursorRef.current = null;
    viewportBackfillAllowanceRef.current = VIEWPORT_BACKFILL_PAGE_LIMIT;
    viewportHeightRef.current = null;
    historyPrefetchArmedRef.current = true;
    scrollbackRetryCountRef.current = 0;
    scrollbackFillRunRef.current += 1;
    scrollbackFillActiveRef.current = false;
    requestViewportBackfillRef.current(false);
    return () => {
      scrollbackFillRunRef.current += 1;
      scrollbackFillActiveRef.current = false;
      if (scrollbackRetryTimerRef.current !== null) {
        globalThis.clearTimeout(scrollbackRetryTimerRef.current);
        scrollbackRetryTimerRef.current = null;
      }
      if (viewportBackfillSettleTimerRef.current !== null) {
        globalThis.clearTimeout(viewportBackfillSettleTimerRef.current);
        viewportBackfillSettleTimerRef.current = null;
      }
      viewportBackfillSettlingRef.current = false;
      if (viewportBackfillRafRef.current.id !== 0) {
        cancelAnimationFrame(viewportBackfillRafRef.current.id);
        viewportBackfillRafRef.current.id = 0;
      }
      if (visibleScrollbackBoundaryRafRef.current !== 0) {
        cancelAnimationFrame(visibleScrollbackBoundaryRafRef.current);
        visibleScrollbackBoundaryRafRef.current = 0;
      }
      scrollbackBoundaryRef.current.rafKey = "";
    };
  }, [sessionId]);
}

function useViewportBackfillObservers(args: {
  sessionId: string;
  managesScrollHistory: boolean;
  itemsLength: number;
  mountedRowKeys: string;
  paging: SessionPaging;
  refs: TranscriptSharedRefs;
}): void {
  const { sessionId, managesScrollHistory, itemsLength, mountedRowKeys, paging, refs } = args;
  const { parentRef, requestViewportBackfillRef } = refs;
  // Re-check after a page lands so a still-short viewport can spend the next
  // bounded allowance. Real overflow or reachedStart stops the chain.
  useLayoutEffect(() => {
    requestViewportBackfillRef.current(false);
  }, [itemsLength, mountedRowKeys, paging?.beforeSeq, paging?.loadingOlder, paging?.reachedStart, sessionId]);
  // Large generated images and rich Markdown can initially reserve enough
  // height to stop viewport hydration, then shrink after decode/fallback or a
  // disclosure settles. Observing only the fixed-height scroll box misses that
  // change because its border box never resized. Watch the retained rows too,
  // and re-measure through the existing RAF-coalesced loader whenever their
  // actual layout changes. Filled/desktop/page-view guards remain centralized
  // in requestViewportBackfillRef, so streaming rows do not create extra loads.
  const needsViewportBackfillObserver =
    managesScrollHistory && refs.followingLive && Boolean(paging && !paging.reachedStart && paging.beforeSeq !== null);
  const rowObserverRef = useRef<ReturnType<typeof createIncrementalRowObserver> | null>(null);
  useEffect(() => {
    const el =
      needsViewportBackfillObserver && typeof ResizeObserver !== "undefined"
        ? parentRef.current
        : null;
    if (!el) return undefined;
    const observer = new ResizeObserver(() => requestViewportBackfillRef.current(false));
    const rows = createIncrementalRowObserver(observer);
    rowObserverRef.current = rows;
    return () => { rows.disconnect(); rowObserverRef.current = null; };
  }, [needsViewportBackfillObserver, sessionId]);
  useEffect(() => {
    const root = parentRef.current;
    if (root) rowObserverRef.current?.sync(root.querySelectorAll("[data-key]"));
  }, [mountedRowKeys, needsViewportBackfillObserver, sessionId]);
}

export interface UseTranscriptHistoryPagingInput {
  sessionId: string;
  pageId: string | undefined;
  managesScrollHistory: boolean;
  desktopNavigation: boolean;
  items: RenderItem[];
  mountedRowKeys: string;
  timeline: Envelope[];
  refs: TranscriptSharedRefs;
}

export function useTranscriptHistoryPaging(input: UseTranscriptHistoryPagingInput) {
  const { sessionId, pageId, managesScrollHistory, desktopNavigation, items, timeline, refs } =
    input;
  const { performanceMonitor } = useServices();
  const surface = useContext(SurfaceContext)?.kind ?? (desktopNavigation ? "desktop" : "mobile");
  const {
    managesScrollHistoryRef,
    viewportBackfillRafRef,
    viewportBackfillPaused,
    requestOlderPageRef,
    requestViewportBackfillRef,
  } = refs;
  const viewportBackfillSettleTimerRef = useRef<number | null>(null);
  const viewportBackfillSettlingRef = useRef(false);
  const viewportBackfillCursorRef = useRef<number | null>(null);
  const scrollbackRetryTimerRef = useRef<number | null>(null);
  const scrollbackFillActiveRef = useRef(false);
  const scrollbackFillRunRef = useRef(0);
  const paging = useSessionPaging(sessionId);
  refs.pagingRef.current = paging;
  const scrollbackBoundaryBootstrapKey = scrollbackBoundaryRequestKey({
    sessionId,
    managed: managesScrollHistory,
    pageId: pageId ?? null,
    beforeSeq: paging?.beforeSeq ?? null,
  });
  if (refs.scrollbackBoundaryRef.current.key !== scrollbackBoundaryBootstrapKey) {
    refs.scrollbackBoundaryRef.current.key = scrollbackBoundaryBootstrapKey;
    refs.scrollbackBoundaryRef.current.requested = false;
  }
  const visibleItemCount = useMemo(() => countVisibleTranscriptItems(items, shouldPaintTranscriptLifecycle), [items]);
  const renderableItemCountRef = useRef(visibleItemCount);
  renderableItemCountRef.current = visibleItemCount;
  const timelineEventCountRef = useRef(timeline.length);
  timelineEventCountRef.current = timeline.length;
  const semanticRecoveryCursorRef = useRef<number | null>(null);
  const [backfillingViewport, setBackfillingViewport] = useSettledState(false);
  const [scrollbackLoading, setScrollbackLoading] = useSettledState(false);
  const [scrollbackFailed, setScrollbackFailed] = useSettledState(false);
  const [scrollbackFillHeight, setScrollbackFillHeight] = useSettledState(0);
  const [showHistoryLoadingFill, setShowHistoryLoadingFill] = useSettledState(false);
  useEffect(() => {
    setShowHistoryLoadingFill(backfillingViewport);
  }, [backfillingViewport]);
  requestOlderPageRef.current = createOlderPageRequester({
    refs,
    performance: performanceMonitor.enabled ? { monitor: performanceMonitor, surface } : null,
    pagingRef: refs.pagingRef,
    scrollbackFillRunRef,
    scrollbackFillActiveRef,
    scrollbackRetryCountRef: refs.scrollbackRetryCountRef,
    scrollbackRetryTimerRef,
    setScrollbackFailed,
    setScrollbackLoading,
    setScrollbackFillHeight,
  });
  useHistoryPagingSessionReset({
    sessionId,
    refs,
    viewportBackfillCursorRef,
    viewportBackfillSettlingRef,
    viewportBackfillSettleTimerRef,
    semanticRecoveryCursorRef,
    scrollbackRetryCountRef: refs.scrollbackRetryCountRef,
    scrollbackRetryTimerRef,
    scrollbackFillRunRef,
    scrollbackFillActiveRef,
    setBackfillingViewport,
    setScrollbackLoading,
    setScrollbackFailed,
    setScrollbackFillHeight,
    setShowHistoryLoadingFill,
  });
  requestViewportBackfillRef.current = (fromResize: boolean): void => {
    if (!managesScrollHistoryRef.current) {
      setBackfillingViewport(false);
      return;
    }
    if (viewportBackfillRafRef.current.id !== 0) {
      if (!fromResize) viewportBackfillRafRef.current.fromResize = false;
      return;
    }
    viewportBackfillRafRef.current.fromResize = fromResize;
    viewportBackfillRafRef.current.id = requestAnimationFrame(() => {
      viewportBackfillRafRef.current.id = 0;
      evaluateViewportBackfillFrame({
        desktopNavigation,
        fromResize: viewportBackfillRafRef.current.fromResize,
        refs,
        renderableItemCountRef,
        timelineEventCountRef,
        semanticRecoveryCursorRef,
        viewportBackfillCursorRef,
        viewportBackfillSettlingRef,
        viewportBackfillSettleTimerRef,
        setBackfillingViewport,
        setScrollbackFailed,
      });
    });
  };
  useViewportBackfillObservers({
    sessionId,
    managesScrollHistory,
    itemsLength: items.length,
    mountedRowKeys: input.mountedRowKeys,
    paging,
    refs,
  });
  useVisibleScrollbackBoundary({
    sessionId,
    itemsLength: items.length,
    mountedRowKeys: input.mountedRowKeys,
    paging,
    scrollbackLoading,
    viewportBackfillCursorRef,
    scrollbackFillActiveRef,
    refs,
  });
  return {
    paging,
    pagingRef: refs.pagingRef,
    visibleItemCount,
    backfillingViewport,
    viewportBackfillPaused,
    viewportBackfillSettlingRef,
    scrollbackLoading,
    scrollbackFailed,
    setScrollbackFailed,
    scrollbackFillHeight,
    showHistoryLoadingFill,
    scrollbackRetryCountRef: refs.scrollbackRetryCountRef,
    scrollbackFillRunRef,
    scrollbackFillActiveRef,
    setScrollbackLoading,
  };
}
