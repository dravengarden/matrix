import { useCallback, useEffect, useLayoutEffect, useMemo, useRef } from "react";
import { isHumanPrompt, type RenderItem } from "../derive";
import type { Envelope } from "../protocol";
import { lastRowBefore, SESSION_REVEAL_EVENT, takeSessionReveal } from "../sessionReveal";
import { resetSticky, setSticky, useScrollNonce, useTopNonce } from "../stickyStore";
import { loadOlder, type QueuedMessage } from "../store";
import { shouldRestoreDetachedAnchor } from "../transcriptFollowIntent";
import {
  hasNewerLiveUserItem,
  hasNewOptimisticDelivery,
  newestTranscriptSeq,
  shouldInterruptTranscriptViewportRestore,
} from "../transcriptRestorePolicy";
import {
  captureFreezeAnchor,
  isTimelineHistoryPrepend,
  restoreFreezeAnchor,
  columnReverseAwayDirection,
  pinTranscriptStoppingMomentum,
  pinTranscriptToLatest,
  revealLocatedTranscriptRow,
  scrollTranscriptToOldest,
  shouldTriggerSessionNonce,
} from "../transcriptScrollAnchor";
import { trackAnchorRestore, transcriptScrollTracker, type TranscriptScrollContext } from "../transcriptScrollTelemetry";
import { watchTranscriptScroll } from "../transcriptScrollWatch";
import {
  restoredTranscriptFollowing,
  shouldContinueTranscriptViewportRestore,
  shouldMaskRestoringTranscript,
  positionTranscriptViewport,
  transcriptViewportRestoreTimedOut,
  shouldWaitForMissingRestoreAnchor,
  TRANSCRIPT_VIEWPORT_RESTORE_MAX_DURATION_MS,
  TRANSCRIPT_VIEWPORT_RESTORE_WATCHDOG_MS,
  TRANSCRIPT_VIEWPORT_RESTORE_SEEK_PAGE_LIMIT,
} from "../transcriptViewport";
import {
  canRestoreTranscriptViewport,
  getTranscriptViewport,
  saveTranscriptViewport,
} from "../transcriptViewportStore";
import { finishRestorePosition, type RestoreHydration, type RestoreLoopArgs } from "./transcriptScrollCore";
import { checkLayoutPrepend, requestTranscriptOldest, type TranscriptSharedRefs } from "./useTranscriptSharedRefs";

export function useTranscriptLocateAndReveal(args: {
  sessionId: string;
  desktopNavigation: boolean;
  managesScrollHistory: boolean;
  items: RenderItem[];
  timelineLength: number;
  selectedToolKey: string | null;
  setSelectedToolKey: React.Dispatch<React.SetStateAction<string | null>>;
  setLocatedToolKey: React.Dispatch<React.SetStateAction<string | null>>;
  locateTimerRef: React.MutableRefObject<number | null>;
  pagingRef: React.RefObject<{ reachedStart: boolean } | undefined>;
  refs: TranscriptSharedRefs;
}) {
  const {
    sessionId,
    desktopNavigation,
    managesScrollHistory,
    items,
    timelineLength,
    selectedToolKey,
    setSelectedToolKey,
    setLocatedToolKey,
    locateTimerRef,
    pagingRef,
    refs,
  } = args;
  const {
    parentRef,
    stick,
    setFollowingLive,
    freezeRef,
    sessionIdRef,
    historyReleaseTimerRef,
    cancelHistoryRelease,
    scheduleHistoryRelease,
  } = refs;
  useEffect(() => {
    const scroller = parentRef.current;
    if (!scroller || desktopNavigation) return;
    return watchTranscriptScroll(scroller, sessionId);
  }, [desktopNavigation, sessionId]);
  const locateTask = useCallback((key: string): void => {
    stick.current = false;
    setFollowingLive(false);
    setSticky(sessionIdRef.current, false);
    freezeRef.current.key = null;
    if (historyReleaseTimerRef.current !== undefined) {
      globalThis.clearTimeout(historyReleaseTimerRef.current);
      historyReleaseTimerRef.current = undefined;
    }
    globalThis.setTimeout(() => {
      const sel = `[data-task-row="${CSS.escape(key)}"]`;
      const row =
        parentRef.current?.querySelector<HTMLElement>(sel) ??
        document.querySelector<HTMLElement>(sel);
      revealLocatedTranscriptRow(parentRef.current, row, freezeRef.current, "[data-task-open]");
    }, 40);
  }, []);
  const locateTool = useCallback((key: string): void => {
    setSelectedToolKey(null);
    stick.current = false;
    setFollowingLive(false);
    setSticky(sessionIdRef.current, false);
    freezeRef.current.key = null;
    setLocatedToolKey(key);
    if (locateTimerRef.current !== null) {
      globalThis.clearTimeout(locateTimerRef.current);
    }
    // Let the cover sheet unmount before scrolling the transcript beneath it.
    globalThis.setTimeout(() => {
      const row =
        parentRef.current?.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`) ?? null;
      revealLocatedTranscriptRow(parentRef.current, row, freezeRef.current);
      locateTimerRef.current = globalThis.setTimeout(() => {
        setLocatedToolKey((current) => (current === key ? null : current));
        locateTimerRef.current = null;
      }, 1400);
    }, 40);
  }, []);
  // A followed link lands on the moment it was made, paging history back in
  // until that row exists. Gives up quietly: the session is open either way.
  const revealKeysRef = useRef(items);
  revealKeysRef.current = items;
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let attempts = 0;
    const seek = (before: number): void => {
      const key = lastRowBefore(revealKeysRef.current.map((item) => item.key), before);
      // locateTool detaches and opens the window before it seeks the DOM row.
      if (key !== undefined) {
        locateTool(key);
        return;
      }
      if (attempts++ >= 80) return;
      if (!pagingRef.current?.reachedStart) {
        void loadOlder(sessionId);
      }
      timer = setTimeout(() => seek(before), 100);
    };
    const reveal = (): void => {
      const before = takeSessionReveal(sessionId);
      if (before === undefined) return;
      attempts = 0;
      globalThis.clearTimeout(timer);
      seek(before);
    };
    reveal();
    globalThis.addEventListener(SESSION_REVEAL_EVENT, reveal);
    return () => {
      globalThis.removeEventListener(SESSION_REVEAL_EVENT, reveal);
      globalThis.clearTimeout(timer);
    };
  }, [locateTool, sessionId]);
  useEffect(() => {
    if (
      managesScrollHistory &&
      selectedToolKey === null &&
      stick.current &&
      parentRef.current !== null &&
      timelineLength > 0
    ) {
      scheduleHistoryRelease();
    }
    return cancelHistoryRelease;
  }, [managesScrollHistory, selectedToolKey, sessionId, timelineLength]);
  return { locateTask, locateTool };
}

function createMissingAnchorSeek(args: RestoreLoopArgs, anchorKey: string | null) {
  const { refs, hydrationRef, scrollbackFillActiveRef, mode } = args;
  const numericKey = anchorKey?.trim() ? Number(anchorKey) : NaN;
  const anchorSeq = Number.isSafeInteger(numericKey) ? numericKey : null;
  const requested = new Set<number>();
  return (elapsedMs: number): boolean => {
    const hydration = hydrationRef.current;
    const paging = mode === "history" ? refs.pagingRef.current : undefined;
    const backfilling = hydration.backfillingViewport || scrollbackFillActiveRef.current;
    const beforeSeq = paging?.beforeSeq;
    const withinBudget = elapsedMs < TRANSCRIPT_VIEWPORT_RESTORE_MAX_DURATION_MS;
    const couldPage = paging && !paging.reachedStart && beforeSeq != null &&
      (anchorSeq === null || hydration.oldestLoadedSeq === null || anchorSeq < hydration.oldestLoadedSeq);
    const seekingOlderAnchor = withinBudget && !hydration.loading && hydration.itemsCount > 0 &&
      !!couldPage && !paging.loadingOlder && !backfilling &&
      requested.size < TRANSCRIPT_VIEWPORT_RESTORE_SEEK_PAGE_LIMIT && !requested.has(beforeSeq);
    if (seekingOlderAnchor) {
      requested.add(beforeSeq);
      refs.requestOlderPageRef.current(true);
    }
    // A loader may outlast the mask. At the soft deadline, settle at the
    // available offset if hydrated, even when its network page is still pending.
    return shouldWaitForMissingRestoreAnchor({
      ...hydration, anchorSeq,
      reachedStart: mode === "page" || !!paging?.reachedStart || !withinBudget,
      loadingOlder: !!paging?.loadingOlder,
      backfilling,
      seekingOlderAnchor,
    });
  };
}

export function startViewportRestoreLoop(args: RestoreLoopArgs): () => void {
  const { sessionId, mode, saved, canRestore, restoreOffset, refs, hydrationRef } = args;
  const {
    parentRef, stick, freezeRef, viewportRestoreActiveRef, cancelViewportRestoreRef,
    setMaskingViewportRestore, requestVisibleScrollbackBoundaryRef,
  } = refs;
  let raf = 0;
  let tries = 0;
  let stableFrames = 0;
  let previousHeight = -1;
  let previousClientHeight = -1;
  let previousTop = Number.NaN;
  let settledAnchorTop: number | null = null;
  let awayDirection: 1 | -1 | undefined;
  const detachedViewport = restoreOffset ? saved : null;
  const hasAnchor = detachedViewport?.anchorKey != null;
  const restoreLiveEdge = mode === "history" && stick.current && detachedViewport === null;
  const restoreStartedAt = performance.now();
  const seekMissingAnchor = createMissingAnchorSeek(args, detachedViewport?.anchorKey ?? null);
  const oldestOffset = (el: HTMLElement, scrollHeight: number): number => {
    const range = Math.max(0, scrollHeight - el.clientHeight);
    return range === 0 ? 0 : (awayDirection ??= columnReverseAwayDirection(el)) * range;
  };
  const cachedAnchor: { row: HTMLElement | null } = { row: null };
  let watchdog: ReturnType<typeof setTimeout>;
  const stop = (): void => {
    cancelAnimationFrame(raf);
    clearTimeout(watchdog);
    cancelViewportRestoreRef.current = () => undefined;
  };
  cancelViewportRestoreRef.current = stop;
  const progress = (elapsedMs: number, anchorPending: boolean) => ({
    tries, stableFrames, liveEdge: restoreLiveEdge,
    anchorFound: hasAnchor ? settledAnchorTop !== null : undefined,
    anchorPending, elapsedMs,
    maxDurationMs: restoreOffset ? TRANSCRIPT_VIEWPORT_RESTORE_MAX_DURATION_MS : TRANSCRIPT_VIEWPORT_RESTORE_WATCHDOG_MS,
  });
  const finish = (timedOut: boolean): void => {
    stop();
    if (!viewportRestoreActiveRef.current) return;
    const el = parentRef.current;
    try {
      finishRestorePosition(args, el, timedOut, settledAnchorTop);
      if (el)
        transcriptScrollTracker(el).onViewportRestore(sessionId, {
          mode, savedFound: canRestore, savedFollowing: saved?.following ?? false,
          savedOffset: canRestore ? saved!.scrollOffset : null, actualScrollTop: el.scrollTop,
          anchorFound: settledAnchorTop !== null, tries, timedOut,
          offsetFallback: hasAnchor && settledAnchorTop === null && !timedOut,
          durationMs: performance.now() - restoreStartedAt,
        });
    } finally {
      viewportRestoreActiveRef.current = false;
      setMaskingViewportRestore(false);
      requestVisibleScrollbackBoundaryRef.current();
    }
  };
  const hydrated = () => !hydrationRef.current.loading && hydrationRef.current.itemsCount > 0;
  const canSettleGeometry = () => !restoreOffset || settledAnchorTop !== null || hydrated();
  const position = (): void => {
    if (!viewportRestoreActiveRef.current) { stop(); return; }
    const el = parentRef.current;
    let usableDetachedPosition = false;
    if (el) {
      const frame = positionTranscriptViewport(el, detachedViewport, stick.current, oldestOffset, cachedAnchor);
      settledAnchorTop = frame.settledAnchorTop;
      if (hasAnchor) {
        freezeRef.current = {
          attr: detachedViewport.anchorAttr ?? "data-key", key: detachedViewport.anchorKey,
          top: detachedViewport.anchorOffset, self: false,
        };
      }
      const geometryReady = canSettleGeometry();
      usableDetachedPosition = restoreOffset && frame.stableOffset && geometryReady;
      const stable = (frame.anchorHeld || Math.abs(frame.scrollHeight - previousHeight) < 0.5 &&
        Math.abs(frame.scrollTop - previousTop) < 0.5) && frame.stableOffset &&
        el.clientHeight === previousClientHeight && geometryReady;
      stableFrames = stable ? stableFrames + 1 : 0;
      previousHeight = frame.scrollHeight;
      previousClientHeight = el.clientHeight;
      previousTop = frame.scrollTop;
    } else {
      stableFrames = 0;
      settledAnchorTop = null;
    }
    tries += 1;
    const elapsedMs = performance.now() - restoreStartedAt;
    const anchorPending = hasAnchor && settledAnchorTop === null && seekMissingAnchor(elapsedMs);
    const state = progress(elapsedMs, anchorPending);
    if (shouldContinueTranscriptViewportRestore(state)) raf = requestAnimationFrame(position);
    // Reveal a reachable detached position at the soft deadline; do not turn it into Following.
    else finish(transcriptViewportRestoreTimedOut(state) && !usableDetachedPosition);
  };
  // Independent of the frame clock: backgrounded WebKit may stop rAF entirely.
  watchdog = setTimeout(() => {
    const el = parentRef.current;
    const geometryUnchanged = el && el.scrollHeight === previousHeight &&
      el.clientHeight === previousClientHeight && Math.abs(el.scrollTop - previousTop) < 0.5;
    finish(!geometryUnchanged || !canSettleGeometry() ||
      transcriptViewportRestoreTimedOut(progress(TRANSCRIPT_VIEWPORT_RESTORE_WATCHDOG_MS, false)));
  }, TRANSCRIPT_VIEWPORT_RESTORE_WATCHDOG_MS);
  raf = requestAnimationFrame(position);
  return () => {
    stop();
    viewportRestoreActiveRef.current = false;
    setMaskingViewportRestore(false);
  };
}

export function useTranscriptViewportRestore(args: {
  sessionId: string;
  pageId: string | undefined;
  managesScrollHistory: boolean;
  desktopNavigation: boolean;
  items: RenderItem[];
  loading: boolean;
  oldestLoadedSeq: number | null;
  backfillingViewport: boolean;
  restoreAnchorKey: string | null | undefined;
  onAnchorRestored: (() => void) | undefined;
  scrollbackFillRunRef: React.MutableRefObject<number>;
  scrollbackFillActiveRef: React.MutableRefObject<boolean>;
  setScrollbackLoading: React.Dispatch<React.SetStateAction<boolean>>;
  refs: TranscriptSharedRefs;
}): void {
  const {
    sessionId,
    pageId,
    managesScrollHistory,
    desktopNavigation,
    items,
    restoreAnchorKey,
    onAnchorRestored,
    scrollbackFillRunRef,
    scrollbackFillActiveRef,
    setScrollbackLoading,
    refs,
  } = args;
  const hydrationRef = useRef<RestoreHydration>({
    loading: args.loading, itemsCount: items.length, oldestLoadedSeq: args.oldestLoadedSeq, backfillingViewport: args.backfillingViewport,
  });
  hydrationRef.current = { loading: args.loading, itemsCount: items.length, oldestLoadedSeq: args.oldestLoadedSeq, backfillingViewport: args.backfillingViewport };
  const {
    parentRef,
    stick,
    setFollowingLive,
    viewportRestoreActiveRef,
    setMaskingViewportRestore,
    restoringProjectionMountRef,
    requestVisibleScrollbackBoundaryRef,
  } = refs;
  useLayoutEffect(() => {
    if (!restoreAnchorKey) return;
    const row = parentRef.current?.querySelector<HTMLElement>(
      `[data-key="${CSS.escape(restoreAnchorKey)}"]`,
    );
    if (!row) return;
    stick.current = false;
    setFollowingLive(false);
    setSticky(sessionId, false);
    row.scrollIntoView({ block: "center", behavior: "auto" });
    onAnchorRestored?.();
  }, [items, onAnchorRestored, restoreAnchorKey, sessionId]);
  useLayoutEffect(() => {
    viewportRestoreActiveRef.current = true;
    if (restoringProjectionMountRef.current) {
      stick.current = false;
      setFollowingLive(false);
      setMaskingViewportRestore(false);
      setSticky(sessionId, false);
      viewportRestoreActiveRef.current = false;
      requestVisibleScrollbackBoundaryRef.current();
      return undefined;
    }
    const mode = managesScrollHistory ? "history" : "page";
    const initial = refs.initialHistory;
    const saved = mode === "history" && initial?.sessionId === sessionId
      ? initial.viewport
      : getTranscriptViewport(sessionId, mode);
    const canRestore = canRestoreTranscriptViewport(saved, mode, pageId ?? null);
    const restoreOffset = canRestore && !saved.following;
    setMaskingViewportRestore(
      shouldMaskRestoringTranscript({
        desktop: desktopNavigation,
        canRestore,
        savedFollowing: saved?.following ?? false,
      }),
    );
    stick.current = restoredTranscriptFollowing({
      canRestore,
      savedFollowing: saved?.following ?? false,
      mode,
    });
    setFollowingLive(stick.current);
    if (stick.current) resetSticky(sessionId);
    else setSticky(sessionId, false);
    if (desktopNavigation && managesScrollHistory && stick.current) {
      // A fresh live edge has no historical offset to converge on. Let the
      // column-reverse layout anchor the new rows, then correct any drift.
      viewportRestoreActiveRef.current = false;
      const frame = requestAnimationFrame(() => {
        const scroller = parentRef.current;
        if (scroller && stick.current) pinTranscriptToLatest(scroller, refs.freezeRef.current);
        requestVisibleScrollbackBoundaryRef.current();
      });
      return () => cancelAnimationFrame(frame);
    }
    return startViewportRestoreLoop({
      sessionId,
      mode,
      saved,
      canRestore,
      restoreOffset,
      hydrationRef,
      refs,
      scrollbackFillRunRef,
      scrollbackFillActiveRef,
      setScrollbackLoading,
    });
  }, [desktopNavigation, managesScrollHistory, pageId, sessionId]);
}

function pinOptimisticArrival(
  sessionId: string,
  itemsLength: number,
  refs: TranscriptSharedRefs,
): () => void {
  const { parentRef, stick, setFollowingLive, freezeRef } = refs;
  const wasFollowing = stick.current;
  refs.prependJumpGuardRef.current = null;
  stick.current = true;
  setFollowingLive(true);
  resetSticky(sessionId);
  freezeRef.current.key = null;
  if (!wasFollowing && parentRef.current) {
    const sc = parentRef.current;
    transcriptScrollTracker(sc).onFollowChanged(
      true,
      "optimistic_send",
      { scrollTop: sc.scrollTop, scrollHeight: sc.scrollHeight, clientHeight: sc.clientHeight },
      {
        sessionId,
        mode: refs.managesScrollHistoryRef.current ? "history" : "page",
        working: refs.workingRef.current,
        windowLive: false,
        itemsCount: itemsLength,
      },
    );
  }
  let frame = 0;
  let attempts = 0;
  const pin = (): void => {
    const el = parentRef.current;
    if (el) pinTranscriptToLatest(el, freezeRef.current);
    if (++attempts < 3) frame = requestAnimationFrame(pin);
  };
  pin();
  return () => cancelAnimationFrame(frame);
}

export function useTranscriptLiveFollowEffects(args: {
  sessionId: string;
  pageId: string | undefined;
  managesScrollHistory: boolean;
  working: boolean;
  items: RenderItem[];
  optimisticMsgs: readonly QueuedMessage[];
  refs: TranscriptSharedRefs;
}): void {
  const { sessionId, pageId, managesScrollHistory, working, items, optimisticMsgs, refs } = args;
  const {
    parentRef,
    stick,
    setFollowingLive,
    freezeRef,
    viewportRestoreActiveRef,
    setMaskingViewportRestore,
    renderPausedRef,
    presentedTimelineRef,
    latestTimelineRef,
    drawerCatchupActiveRef,
    setRenderPausedForScroll,
  } = refs;
  const pageWorkingRef = useRef({
    key: `${sessionId}:${pageId ?? ""}`,
    working,
  });
  const optimisticDeliveryIds = optimisticMsgs.map((message) => message.cmid ?? message.id);
  const optimisticDeliverySignature = optimisticDeliveryIds.join("\u001f");
  const liveUserItemKeys = useMemo(
    () =>
      items.flatMap((item) =>
        item.kind === "message" && item.role === "user" && isHumanPrompt(item.origin)
          ? [item.key]
          : [],
      ),
    [items],
  );
  const liveUserItemSignature = liveUserItemKeys.join("\u001f");
  const newestItemSeq = useMemo(() => newestTranscriptSeq(items.map((item) => item.key)), [items]);
  const previousOptimisticDeliveriesRef = useRef({
    sessionId,
    pageId: pageId ?? "",
    ids: optimisticDeliveryIds,
    newestItemSeq,
  });

  // A fresh local prompt is an explicit request to see the new delivery. Pin it
  // immediately even if the reader had detached from the live edge; do not wait
  // for the first server planning/timeline event to make it visible. Re-pin for
  // two frames so an attachment preview can establish its intrinsic geometry.
  // Also pin when the overlay was reconciled before paint and only the
  // confirmed human row remains — otherwise the bubble sits under the composer
  // until a later stream event happens to follow.
  useLayoutEffect(() => {
    const previous = previousOptimisticDeliveriesRef.current;
    const pageKey = pageId ?? "";
    const samePage = previous.sessionId === sessionId && previous.pageId === pageKey;
    const initialHydration = previous.newestItemSeq === 0 && viewportRestoreActiveRef.current;
    const arrived =
      samePage &&
      (hasNewOptimisticDelivery(previous.ids, optimisticDeliveryIds) ||
        (!initialHydration && hasNewerLiveUserItem(previous.newestItemSeq, liveUserItemKeys)));
    previousOptimisticDeliveriesRef.current = {
      sessionId,
      pageId: pageKey,
      ids: optimisticDeliveryIds,
      newestItemSeq: samePage ? Math.max(previous.newestItemSeq, newestItemSeq) : newestItemSeq,
    };
    if (!arrived) return undefined;
    if (renderPausedRef.current || drawerCatchupActiveRef.current) {
      renderPausedRef.current = false;
      drawerCatchupActiveRef.current = false;
      presentedTimelineRef.current = latestTimelineRef.current;
      setRenderPausedForScroll(false);
    }
    if (
      shouldInterruptTranscriptViewportRestore(
        viewportRestoreActiveRef.current,
        optimisticMsgs.length,
      )
    ) {
      refs.cancelViewportRestoreRef.current();
      viewportRestoreActiveRef.current = false;
      setMaskingViewportRestore(false);
    }
    return pinOptimisticArrival(sessionId, items.length, refs);
  }, [liveUserItemSignature, newestItemSeq, optimisticDeliverySignature, pageId, sessionId]);

  // A live Page is allowed to follow only for the duration of its active turn.
  // As soon as that turn settles, freeze it as an ordinary reading page at its
  // current position. This also clears the shared highlight state so returning
  // to History cannot inherit a stale Page-only follow intent.
  useLayoutEffect(() => {
    const key = `${sessionId}:${pageId ?? ""}`;
    const previous = pageWorkingRef.current;
    pageWorkingRef.current = { key, working };
    if (managesScrollHistory || previous.key !== key || !previous.working || working)
      return undefined;

    stick.current = false;
    setFollowingLive(false);
    setSticky(sessionId, false);
    let raf = 0;
    let tries = 0;
    const freezeSettledPage = (): void => {
      const el = parentRef.current;
      if (el) {
        captureFreezeAnchor(el, freezeRef.current);
        saveTranscriptViewport({
          sessionId,
          mode: "page",
          pageId: pageId ?? null,
          anchorAttr: freezeRef.current.attr,
          anchorKey: freezeRef.current.key,
          anchorOffset: freezeRef.current.top,
          scrollOffset: el.scrollTop,
          following: false,
        });
      }
      if (++tries < 5) raf = requestAnimationFrame(freezeSettledPage);
    };
    raf = requestAnimationFrame(freezeSettledPage);
    return () => cancelAnimationFrame(raf);
  }, [managesScrollHistory, pageId, sessionId, working]);
}

function commitExplicitScrollToBottom(
  sessionId: string,
  itemsLength: number,
  refs: TranscriptSharedRefs,
): () => void {
  const {
    parentRef,
    stick,
    setFollowingLive,
    freezeRef,
    nativeScrollActiveRef,
    managesScrollHistoryRef,
    workingRef,
    renderPausedRef,
    presentedTimelineRef,
    latestTimelineRef,
    drawerCatchupActiveRef,
    setRenderPausedForScroll,
    scheduleHistoryRelease,
  } = refs;
  // An explicit jump-to-bottom supersedes any in-flight detached viewport
  // restore, settle timer, or direct-manipulation follow snapshot.
  refs.cancelViewportRestoreRef.current();
  refs.viewportRestoreActiveRef.current = false;
  refs.setMaskingViewportRestore(false);
  refs.prependJumpGuardRef.current = null;
  refs.prepareExplicitFollowRef.current();
  nativeScrollActiveRef.current = false;
  if (renderPausedRef.current || drawerCatchupActiveRef.current) {
    renderPausedRef.current = false;
    drawerCatchupActiveRef.current = false;
    presentedTimelineRef.current = latestTimelineRef.current;
    setRenderPausedForScroll(false);
  }
  const wasFollowing = stick.current;
  stick.current = true;
  setFollowingLive(true);
  freezeRef.current.key = null;
  const mode = managesScrollHistoryRef.current ? "history" : "page";
  saveTranscriptViewport({
    sessionId,
    mode,
    pageId: mode === "page" ? (refs.pageIdRef.current ?? null) : null,
    anchorAttr: "data-key",
    anchorKey: null,
    anchorOffset: 0,
    scrollOffset: 0,
    following: true,
  });
  scheduleHistoryRelease();
  if (!wasFollowing && parentRef.current) {
    const sc = parentRef.current;
    transcriptScrollTracker(sc).onFollowChanged(
      true,
      "catch_up_tap",
      { scrollTop: sc.scrollTop, scrollHeight: sc.scrollHeight, clientHeight: sc.clientHeight },
      {
        sessionId,
        mode,
        working: workingRef.current,
        windowLive: false,
        itemsCount: itemsLength,
      },
    );
  }
  let raf = 0;
  let tries = 0;
  const pin = (): void => {
    if (!stick.current) return;
    const el = parentRef.current;
    if (el) {
      (tries === 0 ? pinTranscriptStoppingMomentum : pinTranscriptToLatest)(
        el,
        freezeRef.current,
      );
    }
    if (++tries < 5) raf = requestAnimationFrame(pin);
  };
  pin();
  return () => cancelAnimationFrame(raf);
}

// Recover WebKit prepend jumps before paint; a Desktop live-follow append
// needs no anchor measurement until the frame.
export function commitTimelineLayout(
  refs: TranscriptSharedRefs,
  previous: { sessionId: string; timeline: readonly Envelope[] },
  next: readonly Envelope[],
  ctx: TranscriptScrollContext,
  desktopNavigation: boolean,
): (() => void) | undefined {
  const { stick, freezeRef, viewportRestoreActiveRef, nativeScrollActiveRef,
    lastLayoutGeometryRef, prependJumpGuardRef, reportScrollableRef } = refs;
  const el = refs.parentRef.current;
  if (!el) return;
  const history = ctx.mode === "history";
  const sameSession = previous.sessionId === ctx.sessionId;
  if (!sameSession) {
    lastLayoutGeometryRef.current = null;
    prependJumpGuardRef.current = null;
  }
  const before = sameSession ? previous.timeline : [];
  const prepend = isTimelineHistoryPrepend(before, next);
  const deferGeometry = desktopNavigation && history && stick.current && !prepend;
  // Keep the last frame's sample until the deferred measurement replaces it.
  if (deferGeometry) prependJumpGuardRef.current = null;
  const measured = !deferGeometry && checkLayoutPrepend(refs, before, next, ctx);
  if (stick.current) {
    if (!desktopNavigation || !history) pinTranscriptToLatest(el, freezeRef.current);
    freezeRef.current.key = null;
  } else if (shouldRestoreDetachedAnchor(desktopNavigation, nativeScrollActiveRef.current)) {
    if (freezeRef.current.key === null) captureFreezeAnchor(el, freezeRef.current);
    else {
      const top0 = el.scrollTop;
      restoreFreezeAnchor(el, freezeRef.current);
      trackAnchorRestore(el, "timeline_update", true, top0, ctx);
    }
  }
  const recordGeometry = () => {
    lastLayoutGeometryRef.current = {
      scrollTop: el.scrollTop, scrollHeight: el.scrollHeight, clientHeight: el.clientHeight,
    };
  };
  if (measured && lastLayoutGeometryRef.current) {
    // Anchor restoration can change the offset, not the measured extent.
    lastLayoutGeometryRef.current = { ...lastLayoutGeometryRef.current, scrollTop: el.scrollTop };
  } else if (!deferGeometry) recordGeometry();
  const sRaf = requestAnimationFrame(() => {
    if (
      desktopNavigation &&
      history &&
      stick.current &&
      !viewportRestoreActiveRef.current &&
      !nativeScrollActiveRef.current
    ) {
      pinTranscriptToLatest(el, freezeRef.current);
    }
    if (deferGeometry) recordGeometry();
    const geom = lastLayoutGeometryRef.current;
    reportScrollableRef.current(geom ? geom.scrollHeight > geom.clientHeight + 1 : undefined);
  });
  return () => cancelAnimationFrame(sRaf);
}

export function useTranscriptDetachedAndNonceEffects(args: {
  sessionId: string;
  managesScrollHistory: boolean;
  desktopNavigation: boolean;
  itemsLength: number;
  presentedTimeline: Envelope[];
  windowLive: boolean;
  refs: TranscriptSharedRefs;
}): void {
  const {
    sessionId,
    managesScrollHistory,
    desktopNavigation,
    itemsLength,
    presentedTimeline,
    windowLive,
    refs,
  } = args;
  const {
    parentRef,
    stick,
    setFollowingLive,
    freezeRef,
    cancelHistoryRelease,
  } = refs;
  const previousPresentedTimelineRef = useRef({ sessionId, timeline: presentedTimeline });
  useLayoutEffect(() => {
    const behavior = refs.pendingOldestRef.current;
    const el = parentRef.current;
    if (behavior === null || windowLive || !el) return;
    refs.pendingOldestRef.current = null;
    if (!stick.current) scrollTranscriptToOldest(el, behavior);
  }, [windowLive]);
  useLayoutEffect(() => {
    if (!parentRef.current) return;
    const previous = previousPresentedTimelineRef.current;
    previousPresentedTimelineRef.current = { sessionId, timeline: presentedTimeline };
    return commitTimelineLayout(refs, previous, presentedTimeline, {
      sessionId, mode: managesScrollHistory ? "history" : "page",
      working: refs.workingRef.current, windowLive, itemsCount: itemsLength,
    }, desktopNavigation);
  }, [presentedTimeline, sessionId]);
  const scrollNonce = useScrollNonce(sessionId);
  const topNonce = useTopNonce(sessionId);
  const lastNonceRef = useRef({ sessionId, nonce: scrollNonce });
  useEffect(() => {
    if (!shouldTriggerSessionNonce(lastNonceRef.current, sessionId, scrollNonce)) return undefined;
    return commitExplicitScrollToBottom(sessionId, itemsLength, refs);
  }, [scrollNonce, sessionId]);

  // A "to the start" request: stop following, un-window recycled rows, and
  // scroll to the oldest loaded row using the engine's column-reverse sign.
  const lastTopNonceRef = useRef({ sessionId, nonce: topNonce });
  useEffect(() => {
    if (!shouldTriggerSessionNonce(lastTopNonceRef.current, sessionId, topNonce)) return;
    stick.current = false;
    setFollowingLive(false);
    setSticky(sessionId, false);
    freezeRef.current.key = null;
    cancelHistoryRelease();
    requestTranscriptOldest(refs, "smooth");
  }, [sessionId, topNonce]);
}
