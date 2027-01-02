import { readableRows } from "./replyBoundary";
import { createIncrementalRowObserver } from "./incrementalRowObserver";
import { startTransition, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { applySubagentAuthority, useSessionAuthority } from "../backgroundTasks";
import {
  conversationClearEnterMs,
  conversationClearExitMs,
  prefersReducedConversationMotion,
  subscribeConversationClear,
} from "../conversationClearance";
import { hideLiveCrashDuplicate } from "../crashDetail";
import {
  derive,
  isCompactingTail,
  isCompactionCompletionTail,
  isCompactionRequestTail,
  type RenderItem,
} from "../derive";
import { transcriptLocalRows } from "../outgoingDelivery";
import type { Envelope, Status } from "../protocol";
import { retainUnpresentedOptimistic } from "../sendImagePreviews";
import { useSettledState } from "../settledState";
import { canonicalTimeline, type QueuedMessage, useStoreSelector } from "../store";
import { useOutgoingTranscriptRows } from "../useOutgoingQueue";
import type { PendingTranscriptMessage } from "./pendingTranscriptMessage";
import { advanceTimelinePresentation, revealHistoryPrepend } from "../timelinePresentation";
import { toolRuns } from "../tools/runs";
import {
  TRANSCRIPT_LIVE_MOUNTED_ROWS,
  DETACH_ROWS_PER_FRAME,
  detachedSpacerExpansion,
  liveTranscriptMountedRows,
  liveTranscriptWindow,
  needsLiveTranscriptRowMeasurements,
  observedTranscriptBlockSize,
  recycledTranscriptHeight,
  rowHeightIsKnown,
  shouldWindowLiveTranscript,
  typicalTranscriptRowHeight,
} from "../transcriptLiveWindow";
import { columnReverseDistanceFromLatest, restoreFreezeAnchor } from "../transcriptScrollAnchor";
import { shouldPaintTranscriptLifecycle } from "../transcriptLoadingPresentation";
import { deferHistoryPrepend, shouldShowClearedConversationEmptyState } from "../transcriptViewport";
import { completedTurnForkPointMap } from "../turnForkPoints";
import { openCommand } from "../openCommand";
import { hasUnresolvedPermission, isCurrentTurnStreamingItem, shouldPreviewAssistantLinks } from "../turnWaiting";
import { useBackgroundTasks, useStopStates } from "../useBackgroundTasks";
import {
  EMPTY_OPTIMISTIC_MESSAGES,
  itemProgressSignature,
  latestCrash,
  useQuietMinutes,
} from "./TranscriptTailIndicators";
import type { TranscriptSharedRefs } from "./useTranscriptSharedRefs";
import { useDetachedExpansion } from "./transcriptDetachedExpansion";

function useConversationClearAnimation(
  sessionId: string,
  liveItems: RenderItem[],
): {
  items: RenderItem[];
  clearPhase: "idle" | "exit" | "enter";
} {
  const liveItemsRef = useRef(liveItems);
  liveItemsRef.current = liveItems;
  const [exitItems, setExitItems] = useSettledState<typeof liveItems | null>(null);
  const [clearPhase, setClearPhase] = useSettledState<"idle" | "exit" | "enter">("idle");
  useEffect(() => {
    setExitItems(null);
    setClearPhase("idle");
    return subscribeConversationClear((clearedSessionId) => {
      if (clearedSessionId !== sessionId) return;
      const snapshot = liveItemsRef.current;
      if (snapshot.length === 0) return;
      if (
        prefersReducedConversationMotion() ||
        shouldShowClearedConversationEmptyState(snapshot.map((item) => item.kind))
      ) {
        setExitItems(null);
        setClearPhase("idle");
        return;
      }
      setExitItems(snapshot);
      setClearPhase("exit");
    });
  }, [sessionId]);
  useEffect(() => {
    if (clearPhase !== "exit") return undefined;
    const timer = globalThis.setTimeout(() => {
      setExitItems(null);
      setClearPhase("enter");
    }, conversationClearExitMs);
    return () => globalThis.clearTimeout(timer);
  }, [clearPhase]);
  useEffect(() => {
    if (clearPhase !== "enter") return undefined;
    const timer = globalThis.setTimeout(() => {
      setClearPhase("idle");
    }, conversationClearEnterMs);
    return () => globalThis.clearTimeout(timer);
  }, [clearPhase]);
  const items = exitItems ?? liveItems;
  return { items, clearPhase };
}

function useOptimisticTranscriptMessages(
  sessionId: string,
  timeline: Envelope[],
  presentedTimeline: Envelope[],
  visibleItemKeys: ReadonlySet<string> | undefined,
  liveTail: boolean,
) {
  // This device's optimistic chat sends awaiting the daemon echo — rendered as
  // user bubbles below the latest real item (newest at the very bottom). Image
  // prompts stay on this overlay until every content block has been echoed, so
  // the picture does not unmount for an artifact URL fetch.
  const pendingMessages = useStoreSelector(
    (snapshot) => snapshot.optimisticMessages.get(sessionId) ?? EMPTY_OPTIMISTIC_MESSAGES,
  );
  // Canonical echo can drop the store overlay while this renderer is still
  // presenting a frozen timeline. Keep the last local copy until the presented
  // envelopes can actually replace it, otherwise send clears the composer into
  // a hole and the bubble only returns after scroll/drawer catch-up.
  const lingeringOptimisticRef = useRef<{
    sessionId: string;
    messages: readonly QueuedMessage[];
  }>({
    sessionId,
    messages: EMPTY_OPTIMISTIC_MESSAGES,
  });
  if (lingeringOptimisticRef.current.sessionId !== sessionId) {
    lingeringOptimisticRef.current = {
      sessionId,
      messages: EMPTY_OPTIMISTIC_MESSAGES,
    };
  }
  // Local unconfirmed sends are not page keys yet. Filtering them through the
  // current Explore window hid a just-submitted prompt behind the restore
  // skeleton whenever that window was empty or still loading.
  const optimisticMsgs = useMemo(() => {
    // The outbox is a delivery obligation, independent of the page being
    // read. A matching newer prompt must never hide an older held send.
    const fromStore = pendingMessages;
    const merged = retainUnpresentedOptimistic(
      lingeringOptimisticRef.current.messages,
      fromStore,
      presentedTimeline,
      presentedTimeline !== timeline,
    );
    lingeringOptimisticRef.current = { sessionId, messages: merged };
    return merged;
  }, [pendingMessages, presentedTimeline, timeline, sessionId, visibleItemKeys, liveTail]);
  // Only the dispatchable head belongs to the transcript. The shared queue
  // projection gives the Queue panel every other row, including the head
  // again if drain is paused or held (docs/offline-first-sync.md).
  const outgoing = useOutgoingTranscriptRows(sessionId, presentedTimeline);
  const transcriptMsgs = useMemo((): readonly PendingTranscriptMessage[] => {
    // A frozen timeline can retain a local optimistic copy after the store
    // has handed it to Queue or Drafts. Let that home (or the outgoing head)
    // own the message, even before the transcript unfreezes.
    const locals = transcriptLocalRows(optimisticMsgs, outgoing.pendingCmids);
    if (outgoing.rows.length === 0) return locals;
    const local = new Set(locals.flatMap((message) => (message.cmid === undefined ? [] : [message.cmid])));
    const rows = outgoing.rows
      .filter(({ row }) => row.cmid === undefined || !local.has(row.cmid))
      .map(({ row, departed }): PendingTranscriptMessage => ({
        ...row,
        outgoing: departed ? { label: "Sending…", tone: "progress", departed } : { ...outgoing.wait, departed },
      }));
    return rows.length === 0 ? locals : [...rows, ...locals];
  }, [optimisticMsgs, outgoing]);
  const optimisticCmids = useMemo(() => {
    const ids = new Set<string>();
    for (const message of transcriptMsgs) {
      if (message.cmid !== undefined) ids.add(message.cmid);
    }
    return ids;
  }, [transcriptMsgs]);
  return { pendingMessages, optimisticMsgs: transcriptMsgs, optimisticCmids };
}

const RECYCLED_SPACER_LOOKAHEAD_PX = 120;

function useLiveRowMeasurements(
  sessionId: string,
  refs: TranscriptSharedRefs,
  state: {
    items: RenderItem[]; mountedItems: RenderItem[]; seeded: boolean; windowLive: boolean;
    mountedRows: number; liveMountedRows: number | null; followingLive: boolean; expandingRows: number | null;
  },
  mountedRowKeys: string,
  setLiveMountedRows: React.Dispatch<React.SetStateAction<number | null>>,
): void {
  const { parentRef, rowHeightsRef, nativeScrollActiveRef } = refs;
  const measurementState = useRef(state);
  measurementState.current = state;
  const rowObserverRef = useRef<ReturnType<typeof createIncrementalRowObserver> | null>(null);
  const mountedHeightsRef = useRef(new Map<string, number>());
  const scheduleMeasurementRef = useRef<(() => void) | null>(null);
  const { items } = state;
  const needsMeasurements = needsLiveTranscriptRowMeasurements(items.length);
  useEffect(() => {
    // Page View often has only a few semantic rows even when one answer is a
    // very large Markdown document. There is nothing to recycle in that case,
    // so do not observe or measure the giant row at all.
    if (!needsLiveTranscriptRowMeasurements(items.length)) return undefined;
    const root = parentRef.current;
    if (!root || typeof ResizeObserver === "undefined") return undefined;
    const mountedHeights = mountedHeightsRef.current;
    let viewportHeight = 0;
    let measurementFrame = 0;
    const publishMountedRows = (): void => {
      measurementFrame = 0;
      const { items, mountedItems, seeded, windowLive, mountedRows, liveMountedRows, followingLive } = measurementState.current;
      if (nativeScrollActiveRef.current || !followingLive) return;
      const keys = mountedItems.map((item) => item.key);
      const growTo = seeded && windowLive
        ? Math.min(items.length, mountedRows + DETACH_ROWS_PER_FRAME)
        : undefined;
      const needed = liveTranscriptMountedRows(viewportHeight, keys, mountedHeights, growTo);
      if (needed !== null && (liveMountedRows === null || needed > liveMountedRows)) {
        // Keep a coverage floor through streaming so a growing row does not
        // cause older rows to disappear and reappear as its height changes.
        setLiveMountedRows((current) => Math.max(current ?? 0, needed));
      }
    };
    const scheduleMeasurement = (): void => {
      if (measurementFrame === 0 && measurementState.current.followingLive) {
        measurementFrame = requestAnimationFrame(publishMountedRows);
      }
    };
    scheduleMeasurementRef.current = scheduleMeasurement;
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const height = observedTranscriptBlockSize(entry.borderBoxSize, entry.contentRect.height);
        if (entry.target === root) {
          viewportHeight = height;
          continue;
        }
        const key = (entry.target as HTMLElement).dataset["key"];
        if (key && rowHeightIsKnown(entry.target.isConnected, viewportHeight)) {
          rowHeightsRef.current.set(key, height);
          mountedHeights.set(key, height);
        }
      }
      // ResizeObserver can deliver while streamed Markdown is still settling.
      // Coalesce bookkeeping outside the observer callback so it cannot start
      // a resize loop or compete with the current paint.
      scheduleMeasurement();
    });
    observer.observe(root, { box: "border-box" });
    const rows = createIncrementalRowObserver(observer, { box: "border-box" });
    rowObserverRef.current = rows;
    return () => {
      rows.disconnect();
      rowObserverRef.current = null;
      scheduleMeasurementRef.current = null;
      mountedHeights.clear();
      if (measurementFrame !== 0) cancelAnimationFrame(measurementFrame);
    };
    // Text streamed into an existing row keeps the same signature and is
    // handled asynchronously by ResizeObserver instead of re-binding here.
  }, [needsMeasurements, sessionId]);
  useEffect(() => {
    const root = parentRef.current;
    if (!root || !rowObserverRef.current) return;
    const nodes = root.querySelectorAll<HTMLElement>("[data-key]");
    const keys = new Set(Array.from(nodes, (node) => node.dataset["key"]));
    for (const key of mountedHeightsRef.current.keys()) {
      if (!keys.has(key)) mountedHeightsRef.current.delete(key);
    }
    rowObserverRef.current?.sync(nodes);
  }, [mountedRowKeys, needsMeasurements, sessionId]);
  useEffect(() => {
    scheduleMeasurementRef.current?.();
  }, [state.followingLive, state.expandingRows, mountedRowKeys, sessionId]);
}

// Keep the saved row in the seed. Extend toward newer rows first, then
// replace the ordinary older spacer using the same detached expansion budget.
export function historyWindowStart(items: readonly { key: string }[], count: number, anchor?: string | null) {
  const tail = Math.max(0, items.length - count);
  if (!anchor) return tail;
  const index = items.findIndex((item) => item.key === anchor);
  return index < 0 ? tail : Math.min(tail, Math.max(0, index - TRANSCRIPT_LIVE_MOUNTED_ROWS / 2));
}

function useLiveTranscriptWindow(
  sessionId: string,
  items: RenderItem[],
  selectedToolKey: string | null,
  locatedToolKey: string | null,
  refs: TranscriptSharedRefs,
  oldest: number | undefined,
) {
  const {
    parentRef,
    followingLive,
    transcriptOverflowing,
    rowHeightsRef,
    expandRecycledRowsRef,
    nativeScrollActiveRef,
    drawerCatchupStep,
  } = refs;
  const seeded = refs.initialHistory?.windowed === true;
  const [liveMountedRows, setLiveMountedRows] = useState<number | null>(() =>
    seeded ? TRANSCRIPT_LIVE_MOUNTED_ROWS : null
  );
  const [requested, requestExpansion] = useDetachedExpansion(nativeScrollActiveRef);
  const saved = refs.initialHistory?.viewport;
  const restoring = useRef(seeded && saved?.following === false);
  const expandingRows = requested ?? (restoring.current && !followingLive ? TRANSCRIPT_LIVE_MOUNTED_ROWS : null);
  const mountedRows = (followingLive ? liveMountedRows : expandingRows) ?? items.length;
  // A real scrollback prepend must be visible in the commit that acknowledges
  // its cursor. Keep it open until the user returns to the live edge.
  const opened = useRef(false);
  const previous = refs.committedOldestRef.current;
  const prepend = previous !== undefined && oldest !== undefined && oldest < previous &&
    refs.requestingPrefixRef.current;
  const open = prepend || (opened.current && !followingLive);
  useLayoutEffect(() => {
    refs.committedOldestRef.current = oldest;
    opened.current = open;
  }, [oldest, open]);
  const windowLive = !open &&
    shouldWindowLiveTranscript({
      following: followingLive || expandingRows !== null,
      rowCount: items.length,
      overflowing: transcriptOverflowing || seeded,
      mountedRows,
    }) &&
    selectedToolKey === null &&
    locatedToolKey === null;
  const liveWindow = liveTranscriptWindow(items.length, mountedRows);
  const anchor = restoring.current && !followingLive ? saved?.anchorKey : null;
  const start = useMemo(() => windowLive ? historyWindowStart(items, liveWindow.mounted, anchor) : 0,
    [windowLive, items, liveWindow.mounted, anchor]);
  const mountedItems = useMemo(() => windowLive ? items.slice(start, start + liveWindow.mounted) : items,
    [windowLive, items, start, liveWindow.mounted]);
  const missingNewer = items.length - start - mountedItems.length;
  const previousMissing = useRef(missingNewer);
  useLayoutEffect(() => {
    const prior = previousMissing.current;
    previousMissing.current = missingNewer;
    if (prior > 0 && !followingLive && parentRef.current && !nativeScrollActiveRef.current)
      restoreFreezeAnchor(parentRef.current, refs.freezeRef.current);
  }, [missingNewer, followingLive]);
  const recycledHeight = windowLive
    ? recycledTranscriptHeight(
        items.slice(0, start).map((item) => item.key),
        rowHeightsRef.current,
        typicalTranscriptRowHeight(rowHeightsRef.current),
      )
    : 0;
  const mountedRowKeys = useMemo(() => mountedItems.map((item) => item.key).join("\u001f"), [mountedItems]);
  // null normally means fully expanded. During restore the initial null
  // instead supplies the seed, so publish the final count before clearing it.
  const setExpandingRows = (rows: number | null, automatic = false) =>
    requestExpansion(rows === null && restoring.current && windowLive ? items.length : rows, automatic);
  const expanding = !followingLive && windowLive && expandingRows !== null;
  useLayoutEffect(() => {
    if (followingLive || (!windowLive && items.length)) restoring.current = false;
    expandRecycledRowsRef.current = (immediate): void => {
      if (immediate) {
        setExpandingRows(null);
      } else if (followingLive && windowLive) {
        setExpandingRows(mountedRows);
      }
    };
    if (expandingRows === null) return undefined;
    if (!expanding) {
      setExpandingRows(null);
      return undefined;
    }
    // Changing the scroll extent during a wheel/touch sequence can interrupt
    // the browser's native motion. Fill the retained rows in batches once
    // scroll ownership settles, until the whole detached history is mounted.
    if (nativeScrollActiveRef.current) return undefined;
    const frame = requestAnimationFrame(() => {
      if (nativeScrollActiveRef.current) return;
      const next = expandingRows + DETACH_ROWS_PER_FRAME;
      // Filling offscreen retained rows is background work. A new native
      // gesture must be able to preempt it before the ownership recheck.
      startTransition(() => setExpandingRows(next >= items.length ? null : next, true));
    });
    return () => cancelAnimationFrame(frame);
  }, [followingLive, windowLive, expanding, expandingRows, mountedRows, items.length, drawerCatchupStep]);
  useLayoutEffect(() => {
    if (!windowLive) return undefined;
    const root = parentRef.current;
    const spacer = root?.querySelector("[data-transcript-recycled-spacer]");
    if (!root || !spacer) return undefined;
    // Geometry can change without input (for example a resize or Markdown
    // shrink). The actual spacer edge decides when local rows must come back.
    let observing = true;
    const observer = new IntersectionObserver(
      (entries) => {
        const entry = entries.at(-1);
        if (!entry?.isIntersecting || !observing) return;
        const active = nativeScrollActiveRef.current;
        if (expanding) {
          const next = detachedSpacerExpansion(mountedRows, items.length, active);
          if (active) setExpandingRows(next);
          else startTransition(() => setExpandingRows(next, true));
        } else if (!active && entry.intersectionRect.height > 1) {
          setLiveMountedRows((current) => current === null
            ? null
            : Math.max(current, mountedRows + DETACH_ROWS_PER_FRAME));
        }
      },
      { root, rootMargin: expanding ? `${RECYCLED_SPACER_LOOKAHEAD_PX}px 0px 0px` : "0px" },
    );
    observer.observe(spacer);
    return () => {
      observing = false;
      observer.disconnect();
    };
  }, [windowLive, expanding, mountedRows, items.length, drawerCatchupStep]);
  useLiveRowMeasurements(sessionId, refs, { items, mountedItems, seeded, windowLive, mountedRows, liveMountedRows, followingLive, expandingRows }, mountedRowKeys, setLiveMountedRows);
  return { windowLive, mountedItems, mountedRowKeys, recycledHeight };
}

export interface UseTranscriptPresentationInput {
  sessionId: string;
  timeline: Envelope[];
  status: Status;
  connected: boolean;
  desktopNavigation: boolean;
  managesScrollHistory: boolean;
  visibleItemKeys: ReadonlySet<string> | undefined;
  liveTail: boolean;
  refs: TranscriptSharedRefs;
}

function usePresentedTimelineCatchup(
  sessionId: string,
  timeline: Envelope[],
  managesScrollHistory: boolean,
  refs: TranscriptSharedRefs,
): Envelope[] {
  const {
    renderPausedRef,
    presentedTimelineRef,
    latestTimelineRef,
    drawerCatchupActiveRef,
    drawerCatchupStep,
    setDrawerCatchupStep,
    startDrawerCatchupRef,
    setRenderPausedForScroll,
  } = refs;
  // A ref, not React state, freezes the presented timeline. setState on
  // touchstart / swipe-claim is a render on the same frames as the first
  // translate and is the intermittent drawer hitch.
  if (!renderPausedRef.current && !drawerCatchupActiveRef.current) {
    presentedTimelineRef.current = timeline;
    refs.historyPrependDeferredRef.current = false;
  } else if (managesScrollHistory) {
    // Reuse the scroll listener's last sample, not a layout read during a
    // streaming React render. Only an actual older prefix can be deferred.
    const geom = refs.lastLayoutGeometryRef.current;
    const hasOlderPrefix = timeline[0] !== undefined && presentedTimelineRef.current[0] !== undefined &&
      timeline[0].seq < presentedTimelineRef.current[0].seq;
    const deferred = hasOlderPrefix && refs.nativeScrollActiveRef.current && (!geom || deferHistoryPrepend(
      true, geom.scrollHeight - geom.clientHeight - columnReverseDistanceFromLatest(geom.scrollTop),
      geom.clientHeight,
    ));
    // Near the retained edge history is immediately useful. Far from it,
    // keep the prefix frozen until the native gesture releases ownership.
    refs.historyPrependDeferredRef.current = Boolean(deferred);
    if (!deferred) presentedTimelineRef.current = revealHistoryPrepend(presentedTimelineRef.current, timeline);
  }
  const presentedTimeline = presentedTimelineRef.current;
  startDrawerCatchupRef.current = (): void => {
    drawerCatchupActiveRef.current = true;
    startTransition(() => setDrawerCatchupStep((step) => step + 1));
  };
  useEffect(() => {
    if (!drawerCatchupActiveRef.current) return undefined;
    const frame = requestAnimationFrame(() => {
      if (!drawerCatchupActiveRef.current) return;
      const next = advanceTimelinePresentation(
        presentedTimelineRef.current,
        canonicalTimeline(sessionId) ?? latestTimelineRef.current,
        // Keep each Markdown/DOM reconciliation below one display frame while
        // still catching ordinary streamed prose faster than it arrives.
        640,
        2,
      );
      presentedTimelineRef.current = next.timeline;
      if (next.complete) {
        drawerCatchupActiveRef.current = false;
        renderPausedRef.current = false;
        startTransition(() => setRenderPausedForScroll(false));
        return;
      }
      startTransition(() => setDrawerCatchupStep((step) => step + 1));
    });
    return () => cancelAnimationFrame(frame);
  }, [drawerCatchupStep, sessionId]);
  return presentedTimeline;
}

/** A command that waits for an approval does not run yet. */
function useRunningCommand(
  active: boolean,
  items: Parameters<typeof openCommand>[0],
  timeline: Parameters<typeof openCommand>[1],
): string | undefined {
  return useMemo(
    () => active ? openCommand(items, timeline)?.id : undefined,
    [active, items, timeline],
  );
}

export function useTranscriptPresentation(input: UseTranscriptPresentationInput) {
  const {
    sessionId,
    timeline,
    status,
    connected,
    desktopNavigation,
    managesScrollHistory,
    visibleItemKeys,
    liveTail,
    refs,
  } = input;
  const presentedTimeline = usePresentedTimelineCatchup(
    sessionId,
    timeline,
    managesScrollHistory,
    refs,
  );
  // Subagent rows show their reconciled snapshot: a terminal state the bounded
  // tail could not deliver still reaches the row (docs/background-tasks.md).
  const subagentAuthority = useSessionAuthority(sessionId);
  const hasEarlier = useStoreSelector((snapshot) => snapshot.pagination.get(sessionId)?.reachedStart === false);
  const complete = !managesScrollHistory ||
    (!hasEarlier && presentedTimeline[0] === timeline[0]);
  const allItems = useMemo(
    () => readableRows(applySubagentAuthority(derive(presentedTimeline), subagentAuthority), complete),
    [presentedTimeline, subagentAuthority, complete],
  );
  const background = useBackgroundTasks(sessionId, allItems);
  const taskStops = useStopStates();
  const crash = useMemo(() => latestCrash(allItems), [allItems]);
  const crashDetail = crash?.detail ?? null;
  const liveItems = useMemo(() => {
    const visible = visibleItemKeys
      ? allItems.filter((item) => visibleItemKeys.has(item.key))
      : allItems;
    return hideLiveCrashDuplicate(visible, status, crashDetail);
  }, [allItems, visibleItemKeys, status, crashDetail]);
  const { items, clearPhase } = useConversationClearAnimation(sessionId, liveItems);
  const runs = useMemo(() => toolRuns(items), [items]);
  const tools = useMemo(() => runs.flatMap((run) => run.tools), [runs]);
  const [selectedToolKey, setSelectedToolKey] = useState<string | null>(null);
  const [locatedToolKey, setLocatedToolKey] = useState<string | null>(null);
  const locateTimerRef = useRef<number | null>(null);
  const openTool = useCallback((key: string): void => setSelectedToolKey(key), []);
  const closeTool = useCallback((): void => setSelectedToolKey(null), []);

  useEffect(() => {
    if (selectedToolKey !== null && !tools.some((tool) => tool.key === selectedToolKey)) {
      setSelectedToolKey(null);
    }
  }, [selectedToolKey, tools]);

  useEffect(
    () => () => {
      if (locateTimerRef.current !== null) {
        globalThis.clearTimeout(locateTimerRef.current);
      }
    },
    [],
  );
  const busy = status === "busy";
  const working = connected && busy && liveTail;
  refs.workingRef.current = working;
  const isLive = status === "starting" || status === "running" || status === "busy";
  const desktopForkPoints = useMemo(
    () => desktopNavigation
      ? completedTurnForkPointMap(allItems, status === "busy" || status === "starting")
      : undefined,
    [allItems, desktopNavigation, status],
  );
  const lastIdx = items.length - 1;
  const lastItem = lastIdx >= 0 ? items[lastIdx] : undefined;
  const lastSig = itemProgressSignature(lastItem, items.length);
  const waitingOnHuman = useMemo(() => hasUnresolvedPermission(items), [items]);
  const runningCommand = useRunningCommand(working && !waitingOnHuman, allItems, presentedTimeline);
  const quietMin = useQuietMinutes(sessionId, lastSig, working, waitingOnHuman);
  const lastIsStreamingAssistant = isCurrentTurnStreamingItem(working, lastItem, timeline);
  const streamingRowKey = lastIsStreamingAssistant ? (lastItem?.key ?? null) : null;
  const previewLinksRowKey = shouldPreviewAssistantLinks(
    liveTail, busy, lastItem, presentedTimeline, timeline,
  ) ? (lastItem?.key ?? null) : null;
  const compacting = working && isCompactingTail(presentedTimeline);
  const showLiveCompactionRequest = working && isCompactionRequestTail(presentedTimeline);
  const compactedAtTail = isCompactionCompletionTail(presentedTimeline);
  // An open command is worth saying also below a finished "I wait for it".
  const showTrailingDots = working && !compacting && !compactedAtTail &&
    (!lastIsStreamingAssistant || runningCommand !== undefined);
  const { pendingMessages, optimisticMsgs, optimisticCmids } = useOptimisticTranscriptMessages(
    sessionId,
    timeline,
    presentedTimeline,
    visibleItemKeys,
    liveTail,
  );
  const paintedItems = useMemo(() => items.filter((item) =>
    // Provenance belongs in Settings. Pending echoes already have a bubble.
    item.kind !== "forked" &&
    (item.kind !== "lifecycle" || shouldPaintTranscriptLifecycle(item.status)) &&
    !(item.kind === "message" && item.role === "user" &&
      item.cmid !== undefined && optimisticCmids.has(item.cmid)),
  ), [items, optimisticCmids]);
  const { windowLive, mountedItems, mountedRowKeys, recycledHeight } = useLiveTranscriptWindow(
    sessionId,
    paintedItems,
    selectedToolKey,
    locatedToolKey,
    refs,
    presentedTimeline[0]?.seq,
  );
  return {
    presentedTimeline,
    allItems,
    background,
    taskStops,
    crash,
    crashDetail,
    items,
    clearPhase,
    runs,
    tools,
    selectedToolKey,
    setSelectedToolKey,
    locatedToolKey,
    setLocatedToolKey,
    locateTimerRef,
    openTool,
    closeTool,
    working,
    isLive,
    desktopForkPoints,
    lastSig,
    runningCommand,
    waitingOnHuman,
    quietMin,
    streamingRowKey,
    previewLinksRowKey,
    compacting,
    showLiveCompactionRequest,
    showTrailingDots,
    pendingMessages,
    optimisticMsgs,
    windowLive,
    mountedItems,
    mountedRowKeys,
    recycledHeight,
    paintedItems,
  };
}
