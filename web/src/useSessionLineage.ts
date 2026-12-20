import { useCallback, useEffect, useRef, useState } from "react";
import {
  cachedAncestorSegment,
  cachedSessionLineage,
  fetchLineageHistoryPage,
  fetchSessionLineage,
  lineageCacheRevision,
  LINEAGE_CHANGED,
  mergeAncestorEvents,
  setCachedAncestorSegment,
  type LineageHistoryPageResponse,
  type LineageHop,
  type SessionLineageResponse,
} from "./ancestorHistory";
import { CONTEXT_CHANGED } from "./sessionContext";
import type { Envelope } from "./protocol";
import { conn } from "./store";
import { absorbedSeqs, mergeEvents } from "./storeTimeline";
import { inheritedLineage } from "./successorHandoff";

const MAX_UNSEALED_RETRIES = 5;

export interface LoadedAncestorSegment {
  hop: LineageHop;
  events: Envelope[];
  nextBeforeSeq: number | null;
  reachedStart: boolean;
  isSealed: boolean;
  loading: boolean;
  error: string;
  /** Set while the events are this device's own copy of the source: where that
   * copy starts. The first sealed page confirms it in place. */
  inherited: { nextBeforeSeq: number | null } | null;
}

export interface SessionLineageView {
  lineage: SessionLineageResponse | null;
  segments: LoadedAncestorSegment[];
  loadingLineage: boolean;
  hasEarlier: boolean;
  loadingEarlier: boolean;
  loadEarlier: () => void;
  refresh: () => void;
}

/** The same array when nothing is cut, so derived rows keep their identity. */
function eventsBelow(events: Envelope[], before: number | null): Envelope[] {
  if (before === null || !events.some((event) => event.seq >= before)) return events;
  return events.filter((event) => event.seq < before);
}

function seedSegment(childSessionId: string, hop: LineageHop): LoadedAncestorSegment {
  const canLoad =
    hop.before_seq !== null &&
    hop.before_seq > 0 &&
    (hop.history_state === "live" || hop.history_state === "archived");
  const cached = canLoad
    ? cachedAncestorSegment(childSessionId, hop.session_id, hop.edge_version)
    : undefined;
  if (cached) {
    return {
      hop,
      events: cached.events,
      nextBeforeSeq: cached.nextBeforeSeq,
      reachedStart: cached.reachedStart,
      isSealed: cached.isSealed,
      loading: false,
      error: "",
      inherited: null,
    };
  }
  const own = canLoad ? inheritedLineage(childSessionId) : undefined;
  if (own?.lineage.hops[0]?.session_id === hop.session_id) {
    return {
      hop,
      events: eventsBelow(own.segment.events, hop.before_seq),
      nextBeforeSeq: hop.before_seq,
      reachedStart: own.segment.reachedStart,
      isSealed: false,
      loading: false,
      error: "",
      inherited: { nextBeforeSeq: own.segment.nextBeforeSeq },
    };
  }
  return {
    hop,
    events: [],
    nextBeforeSeq: canLoad ? hop.before_seq : null,
    reachedStart: !canLoad,
    isSealed: !canLoad,
    loading: canLoad,
    error: "",
    inherited: null,
  };
}

/** Carry segments already on screen over to a new lineage response. A hop
 * whose frozen prefix is unchanged keeps its events, rows and position. */
export function reconcileSegments(
  childSessionId: string,
  current: readonly LoadedAncestorSegment[],
  hops: readonly LineageHop[],
): LoadedAncestorSegment[] {
  const next: LoadedAncestorSegment[] = [];
  for (let index = 0; index < Math.max(1, current.length); index += 1) {
    const hop = hops[index];
    if (!hop) break;
    const shown = current[current.length - 1 - index];
    const same =
      shown !== undefined &&
      shown.events.length > 0 &&
      shown.hop.session_id === hop.session_id &&
      shown.hop.edge_version === hop.edge_version &&
      (shown.inherited !== null || shown.hop.before_seq === hop.before_seq);
    if (!same) {
      next.unshift(seedSegment(childSessionId, hop));
      break;
    }
    next.unshift({
      ...shown,
      hop,
      events: eventsBelow(shown.events, hop.before_seq),
      nextBeforeSeq: shown.inherited ? hop.before_seq : shown.nextBeforeSeq,
      loading: false,
      error: "",
    });
  }
  return next;
}

function inheritedJoins(events: readonly Envelope[], page: readonly Envelope[]): boolean {
  const last = events.at(-1);
  const first = page[0];
  if (!last || !first || last.seq + 1 >= first.seq) return true;
  return [...(absorbedSeqs.get(last) ?? [])].some((seq) => seq + 1 >= first.seq);
}

/** Confirm this device's copy against the Controller's newest page. The copy
 * usually reaches further back, so its start stays the paging cursor. */
function confirmInherited(
  seg: LoadedAncestorSegment,
  hop: LineageHop,
  page: LineageHistoryPageResponse,
): Pick<LoadedAncestorSegment, "events" | "nextBeforeSeq" | "reachedStart"> {
  const pageStart = page.reached_start ? null : page.next_before_seq;
  if (pageStart !== null && !inheritedJoins(seg.events, page.events)) {
    return {
      events: mergeAncestorEvents([], page.events, hop.before_seq ?? undefined),
      nextBeforeSeq: pageStart,
      reachedStart: false,
    };
  }
  // The live merge also knows which raw events a streamed row already absorbed.
  const merged =
    mergeEvents(new Map([[hop.session_id, seg.events]]), hop.session_id, page.events).get(
      hop.session_id,
    ) ?? seg.events;
  const ownStart = seg.reachedStart ? null : (seg.inherited?.nextBeforeSeq ?? null);
  const nextBeforeSeq =
    pageStart === null || ownStart === null ? null : Math.min(pageStart, ownStart);
  return {
    events: eventsBelow(merged, hop.before_seq),
    nextBeforeSeq,
    reachedStart: nextBeforeSeq === null,
  };
}

function updateSegment(
  segments: LoadedAncestorSegment[],
  hopId: string,
  patch: (seg: LoadedAncestorSegment) => LoadedAncestorSegment,
): LoadedAncestorSegment[] {
  return segments.map((seg) => (seg.hop.session_id === hopId ? patch(seg) : seg));
}

function applyFetchedHopPage(
  sessionId: string,
  seg: LoadedAncestorSegment,
  hop: LineageHop,
  page: LineageHistoryPageResponse,
  cursor: number,
  replace: boolean,
  keepCached: boolean,
): LoadedAncestorSegment {
  const sealed = page.is_sealed !== false;
  // An unsealed page can still miss the newest rows this device already has.
  if (seg.inherited && !sealed) return { ...seg, loading: false, error: "" };
  const confirmed = seg.inherited ? confirmInherited(seg, hop, page) : null;
  const events = confirmed?.events ?? mergeAncestorEvents(replace ? [] : seg.events, page.events, hop.before_seq ?? undefined);
  const nextBeforeSeq = confirmed ? confirmed.nextBeforeSeq : sealed ? page.next_before_seq : cursor;
  const reachedStart = confirmed?.reachedStart ?? (sealed && (page.reached_start || page.next_before_seq === null));
  if (keepCached) {
    setCachedAncestorSegment(sessionId, hop.session_id, hop.edge_version, {
      events, nextBeforeSeq, reachedStart, isSealed: sealed,
    });
  }
  return { ...seg, events, nextBeforeSeq, reachedStart, isSealed: sealed, loading: false, error: "", inherited: null };
}

function scheduleRetry(delayMs: number, signal: AbortSignal, fn: () => void): void {
  if (signal.aborted) return;
  const timer = setTimeout(() => {
    signal.removeEventListener("abort", onAbort);
    if (!signal.aborted) fn();
  }, delayMs);
  const onAbort = (): void => clearTimeout(timer);
  signal.addEventListener("abort", onAbort, { once: true });
}

function segmentNeedsFetch(seg: LoadedAncestorSegment): boolean {
  // Older pages wait for the reader; only missing or unconfirmed rows load now.
  const incomplete = seg.events.length === 0 ? !seg.reachedStart || !seg.isSealed : !seg.isSealed;
  return incomplete && seg.nextBeforeSeq !== null && seg.nextBeforeSeq > 0;
}

interface LineageState {
  lineage: SessionLineageResponse | null;
  segments: LoadedAncestorSegment[];
}

/** What this device can already show, decided before the first paint. */
function knownLineage(sessionId: string, enabled: boolean): LineageState {
  const lineage = enabled
    ? (cachedSessionLineage(sessionId) ?? inheritedLineage(sessionId)?.lineage ?? null)
    : null;
  const first = lineage?.hops[0];
  return { lineage, segments: first ? [seedSegment(sessionId, first)] : [] };
}

/** Loads child-scoped lineage metadata and independent read-only ancestor
 *  history segments. A successor created moments ago starts from the source
 *  this device was showing (`successorHandoff.ts`); the Controller's frozen
 *  prefix then confirms it in place. Every other segment comes only from pages
 *  bounded by `(childId, hopId, edgeVersion)` and `< before_seq`, and unsealed
 *  tails retry until flushed. */
export function useSessionLineage(
  sessionId: string,
  enabled: boolean,
): SessionLineageView {
  const [initial] = useState(() => knownLineage(sessionId, enabled));
  const [lineage, setLineage] = useState(initial.lineage);
  const [segments, setSegments] = useState(initial.segments);
  const [loadingLineage, setLoadingLineage] = useState(enabled && cachedSessionLineage(sessionId) === undefined);
  const [refreshTick, setRefreshTick] = useState(0);
  const abortRef = useRef<AbortController | null>(null);
  const segmentsRef = useRef(segments);
  segmentsRef.current = segments;

  const refresh = useCallback(() => setRefreshTick((tick) => tick + 1), []);

  const fetchHopPage = useCallback(
    async (hop: LineageHop, cursor: number, replace: boolean, signal: AbortSignal, attempt = 0): Promise<void> => {
      if (hop.before_seq === null || hop.before_seq === 0) return;
      if (attempt === 0) {
        // Confirming rows already on screen is not something to wait for.
        setSegments((cur) => updateSegment(cur, hop.session_id, (seg) => ({ ...seg, loading: !seg.inherited, error: "" })));
      }
      const revision = lineageCacheRevision();
      const result = await fetchLineageHistoryPage(
        sessionId,
        hop.session_id,
        cursor,
        hop.edge_version,
        conn.version() ?? "0",
        signal,
      );
      if (signal.aborted) return;
      if (result.kind === "conflict") {
        refresh();
        return;
      }
      if (result.kind === "error") {
        setSegments((cur) =>
          updateSegment(cur, hop.session_id, (seg) => ({ ...seg, loading: false, error: seg.inherited ? "" : "Could not load earlier messages." })),
        );
        return;
      }
      const { page } = result;
      setSegments((cur) =>
        signal.aborted ? cur : updateSegment(cur, hop.session_id, (seg) =>
          applyFetchedHopPage(sessionId, seg, hop, page, cursor, replace, revision === lineageCacheRevision()),
        ),
      );
      if (page.is_sealed === false && attempt < MAX_UNSEALED_RETRIES) {
        scheduleRetry(Math.min(250 * 2 ** attempt, 2000), signal, () => {
          void fetchHopPage(hop, cursor, false, signal, attempt + 1);
        });
      }
    },
    [refresh, sessionId],
  );

  useEffect(() => {
    const onInvalidate = (event: Event): void => {
      const detail = (event as CustomEvent<{ sessionId?: string }>).detail;
      if (!detail?.sessionId || detail.sessionId === sessionId) refresh();
    };
    window.addEventListener(LINEAGE_CHANGED, onInvalidate);
    window.addEventListener(CONTEXT_CHANGED, onInvalidate);
    return () => {
      window.removeEventListener(LINEAGE_CHANGED, onInvalidate);
      window.removeEventListener(CONTEXT_CHANGED, onInvalidate);
    };
  }, [refresh, sessionId]);

  useEffect(() => {
    abortRef.current?.abort();
    if (!enabled) {
      setLineage(null);
      setSegments([]);
      setLoadingLineage(false);
      return undefined;
    }
    const controller = new AbortController();
    abortRef.current = controller;
    let active = true;
    const known = knownLineage(sessionId, true);
    if (known.segments.length > 0) {
      setLineage(known.lineage);
      setSegments((prev) => (prev.length > 0 ? prev : known.segments));
    }
    setLoadingLineage(cachedSessionLineage(sessionId) === undefined);
    void fetchSessionLineage(sessionId, controller.signal).then((data) => {
      if (!active || controller.signal.aborted) return;
      setLoadingLineage(false);
      // A failed refresh says nothing new about the history on screen.
      if (!data && segmentsRef.current.length > 0) return;
      setLineage(data);
      const next = reconcileSegments(sessionId, segmentsRef.current, data?.hops ?? []);
      setSegments(next);
      for (const segment of next) {
        if (segmentNeedsFetch(segment)) {
          void fetchHopPage(segment.hop, segment.nextBeforeSeq!, segment.events.length === 0, controller.signal);
        }
      }
    });
    return () => {
      active = false;
      controller.abort();
    };
  }, [enabled, fetchHopPage, refreshTick, sessionId]);

  const oldestSegment = segments[0];
  const nextHop = lineage && segments.length < lineage.hops.length ? lineage.hops[segments.length] : undefined;
  const hasEarlier = Boolean(
    (oldestSegment && !oldestSegment.reachedStart && oldestSegment.nextBeforeSeq !== null) || nextHop,
  );
  const loadingEarlier = segments.some((seg) => seg.loading);

  const loadEarlier = useCallback(() => {
    const signal = abortRef.current?.signal ?? new AbortController().signal;
    if (oldestSegment && !oldestSegment.reachedStart && oldestSegment.nextBeforeSeq !== null) {
      void fetchHopPage(oldestSegment.hop, oldestSegment.nextBeforeSeq, false, signal);
      return;
    }
    if (!nextHop) return;
    const seeded = seedSegment(sessionId, nextHop);
    setSegments((current) => [seeded, ...current]);
    if (segmentNeedsFetch(seeded)) {
      void fetchHopPage(nextHop, seeded.nextBeforeSeq!, seeded.events.length === 0, signal);
    }
  }, [fetchHopPage, nextHop, oldestSegment, sessionId]);

  return { lineage, segments, loadingLineage, hasEarlier, loadingEarlier, loadEarlier, refresh };
}
