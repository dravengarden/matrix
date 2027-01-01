import { isUiResponsePending } from "../stallContext";
import { isUiTelemetryBusy } from "../uiTelemetry";
import { createPrefetchRunner, prefetchCandidates } from "../hydrationScheduler";
import { canPrefetchTranscriptSession, TRANSCRIPT_SESSION_CACHE_LIMIT } from "../transcriptSessionCache";
import { peekedSessions, readAheadSources, rt, sessionHydrations, touchTranscriptSession } from "./state";

// --- Background tail prefetch (docs/offline-first-sync.md §3, P2) ----------
// After the opened session's bootstrap settles, fetch the tails of busy
// sessions and the transcript MRU so a switch, or a later offline open, paints
// from cache. A weak connection has only one spare read, while idle.
export const weakLine = (): boolean =>
  (globalThis as { matrixWeakLine?: () => boolean }).matrixWeakLine?.() === true;
const speculative = new Map<string, AbortController>();
let quietAt = 0;
export function prioritizeOpening(id: string): void {
  // Give the foreground bootstrap a paint and the viewport a chance to
  // request its first missing page before starting another session.
  quietAt = performance.now() + 600;
  prefetch.cancel(id);
}
function pauseAhead(): void {
  if (!weakLine() && speculative.size === 0) return;
  quietAt = performance.now() + 600;
  prefetch.cancel(rt.openedSessionId);
  deferPrefetch();
}
for (const type of ["pointerdown", "keydown", "input", "wheel", "touchmove"]) {
  globalThis.addEventListener?.(type, pauseAhead, { capture: true, passive: true });
}
export const prefetch = createPrefetchRunner({
  get concurrency() { return weakLine() ? 1 : 2; },
  start: (sessionId): Promise<void> => {
    if (rt.productSessionAbandoned || rt.productSessionPausedForAuth || !rt.state.connected || sessionId === rt.openedSessionId ||
      sessionHydrations.has(sessionId) || rt.state.hydrated.has(sessionId) ||
      !canPrefetchTranscriptSession(rt.transcriptSessionCache, sessionId) ||
      deferPrefetch() || !rt.state.sessions.some((session) => session.id === sessionId &&
        !session.closing && session.trashed_at_ms === undefined && session.history_unavailable === undefined)) return Promise.resolve();
    touchTranscriptSession(sessionId);
    if (rt.cachedTailSessions.has(sessionId) &&
        rt.state.sessions.find(row => row.id === sessionId)?.status !== "busy")
      return rt.ops.restoreReplicaTail(sessionId);
    const reading = rt.ops.hydrateSession(sessionId);
    const controller = sessionHydrations.get(sessionId)?.controller;
    if (controller) speculative.set(sessionId, controller);
    return reading.then(() => {
      const source = rt.state.transcriptSources.get(sessionId);
      if (!controller?.signal.aborted && rt.openedSessionId !== sessionId && source?.source === "live")
        readAheadSources.add(source);
    }).finally(() => speculative.delete(sessionId));
  },
  abort: (sessionId): void => {
    // A foreground replacement or an open child panel owns its own read.
    if (!peekedSessions.has(sessionId)) speculative.get(sessionId)?.abort();
  },
});

// A mounted reader may add one page of reserve only between other reads.
// The active viewport fill and explicit scrolling never wait on this check.
export function idleHistoryReserve(session: string): number {
  if (rt.productSessionAbandoned || !rt.state.connected || rt.openedSessionId !== session ||
      !rt.socketReady || sessionHydrations.size || isUiResponsePending() || isUiTelemetryBusy() ||
      performance.now() < quietAt || globalThis.document?.visibilityState === "hidden" ||
      rt.state.pagination.get(session)?.loadingOlder) return 0;
  return weakLine() ? 0.5 : 3;
}

let quietPrefetch: ReturnType<typeof setTimeout> | undefined;
function deferPrefetch(): boolean {
  // The open conversation still fills its screen, one page after another.
  const open = rt.openedSessionId === undefined ? undefined : rt.state.pagination.get(rt.openedSessionId);
  if (open?.loadingOlder === true) quietAt = Math.max(quietAt, performance.now() + 600);
  const waiting = performance.now() < quietAt || isUiResponsePending() ||
    globalThis.document?.visibilityState === "hidden" ||
    (rt.openedSessionId !== undefined && sessionHydrations.has(rt.openedSessionId));
  if (!isUiTelemetryBusy() && !waiting) return false;
  quietPrefetch ??= setTimeout(() => {
    quietPrefetch = undefined;
    schedulePrefetchAfterActive();
  }, 500);
  return true;
}

export function schedulePrefetch(): void {
  if (
    !rt.liveBootstrapped || !rt.state.connected || rt.productSessionAbandoned || rt.productSessionPausedForAuth ||
    !rt.state.sessionsLoaded || globalThis.document?.visibilityState === "hidden" || deferPrefetch()
  ) return;
  prefetch.schedule(prefetchCandidates({
    sessions: rt.state.sessions,
    activeId: rt.openedSessionId,
    recent: rt.transcriptSessionCache,
    hydrated: rt.state.hydrated,
    ...(rt.state.sessionsSource === "live" ? { stored: rt.cachedTailSessions, restoreStored: true } : {}),
    // Leave one MRU slot for the opened session; it is also pinned against
    // eviction, because prefetch rounds keep touching new ids over time.
    limit: TRANSCRIPT_SESSION_CACHE_LIMIT - 1,
    capacity: TRANSCRIPT_SESSION_CACHE_LIMIT,
  }));
}

/** P3: a Desktop hover (or any pointer intent) on a sessions row fetches that
 * one tail ahead of the queued P2 work, so the switch paints at once. */
export function prefetchSessionTail(sessionId: string): void {
  if (
    !rt.liveBootstrapped || !rt.state.connected || rt.productSessionAbandoned || rt.productSessionPausedForAuth ||
    sessionId === rt.openedSessionId || rt.state.hydrated.has(sessionId) ||
    !canPrefetchTranscriptSession(rt.transcriptSessionCache, sessionId) ||
    !rt.state.sessions.some((session) => session.id === sessionId)
  ) return;
  prefetch.schedule([sessionId]);
}

/** P1 first: the opened session's bootstrap settles before P2 spends. */
export function schedulePrefetchAfterActive(): void {
  const active = rt.openedSessionId === undefined
    ? undefined
    : sessionHydrations.get(rt.openedSessionId);
  if (active === undefined) {
    schedulePrefetch();
    return;
  }
  void active.promise.then(schedulePrefetch, schedulePrefetch);
}
