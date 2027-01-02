import { weakLine } from "./readAhead";
import { REPLICA_TAIL_MAX_EVENTS } from "../replicaTail";
import { apiFetch, apiFetchJson } from "../api/httpClient";
import { isFreshHydration } from "../hydrationScheduler";
import { networkDiagnostic, networkLoad } from "../networkUiTelemetry";
import { receiveTaskAcknowledgements, reconcileSubagents, timelineHighWater } from "../backgroundTasks";
import { dropEventsBefore } from "../canonicalTimeline";
import { shouldApplyHydratedConfigOptions } from "../configOptionsHydration";
import { linkTimeline } from "../derive";
import { optimisticQuestionKey } from "../explore/optimisticPages";
import { HISTORY_FETCH_TIMEOUT_MS, SNAPSHOT_GAP_FILL_PAGES, fetchHistoryPage as fetchHistoryPageVersioned, fetchPreviousQuestionPage as fetchPreviousQuestionPageVersioned, fetchQuestionPage as fetchQuestionPageVersioned } from "../historyFetch";
import { reportClientLog } from "../observability";
import { type SessionBootstrapResponse } from "../protocol";
import { mergeEvents } from "../storeTimeline";
import { streamEpoch } from "../streamFold";
import { retainTimelineState, retainedEventCountForRows } from "../timelineRetention";
import { transcriptNeedsHydration, transcriptRetryDelay } from "../transcriptHydrationPolicy";
import { ACTIVE_HISTORY_HIGH_WATER, ACTIVE_HISTORY_RENDER_ROWS, ACTIVE_HISTORY_TAIL, INACTIVE_HISTORY_TAIL, SESSION_HYDRATION_RETRY_DELAYS_MS } from "./types";
import { closedGaps, completeQuestionPages, configOptionsRevisions, holdStorePresentation, inFlightLoadOlder, notify, peekedSessions, qClients, qFailure, qStatus, recentHydrations, replica, rt, sessionHydrationRetryTimers, sessionHydrations, setInteractiveState, setState, snapshotGapFills, transcriptEpoch, transcriptIsCached } from "./state";
import { keepOlder, keptOlderPage, persistHeld, scheduleReplicaTail, setTranscriptSyncState } from "./replica";

// Immutable pages survive Web deploys. Bump only for incompatible history payloads.
const HISTORY_SCHEMA_VERSION = "history-v1";

function fetchHistoryPage(
  sessionId: string,
  beforeSeq: number,
  signal?: AbortSignal,
) {
  return fetchHistoryPageVersioned(sessionId, beforeSeq, HISTORY_SCHEMA_VERSION, signal);
}

/** Backfill the middle of a reconnect join: cached prefix + snapshot tail
 *  with no overlap. Scrollback only prepends older than the window, so a user
 *  prompt between those runs would otherwise stay missing. */
export async function fillSnapshotJoinGap(
  sessionId: string,
  beforeSeq: number,
  untilSeq: number,
): Promise<void> {
  const epoch = transcriptEpoch.get(sessionId) ?? 0;
  const thisFill = (snapshotGapFills.get(sessionId) ?? 0) + 1;
  snapshotGapFills.set(sessionId, thisFill);
  await joinGap(sessionId, beforeSeq, untilSeq, epoch, thisFill);
  closedGaps.set(sessionId, Math.max(thisFill, closedGaps.get(sessionId) ?? 0));
}

async function joinGap(
  sessionId: string,
  beforeSeq: number,
  untilSeq: number,
  epoch: number,
  thisFill: number,
): Promise<void> {
  let cursor = beforeSeq;
  // Lowest seq known to be contiguous with the snapshot tail. When the join
  // cannot be closed, everything older is dropped rather than left as a silent
  // hole: the transcript stays one continuous run and ordinary scrollback
  // (`loadOlder`) pages the rest back in on demand.
  let coveredFrom = beforeSeq;
  for (let page = 0; page < SNAPSHOT_GAP_FILL_PAGES; page += 1) {
    if (
      (transcriptEpoch.get(sessionId) ?? 0) !== epoch ||
      snapshotGapFills.get(sessionId) !== thisFill
    ) {
      return;
    }
    const controller = new AbortController();
    const timeout = globalThis.setTimeout(
      () => controller.abort("history request timed out"),
      HISTORY_FETCH_TIMEOUT_MS,
    );
    const data = await fetchHistoryPage(sessionId, cursor, controller.signal);
    globalThis.clearTimeout(timeout);
    if (
      (transcriptEpoch.get(sessionId) ?? 0) !== epoch ||
      snapshotGapFills.get(sessionId) !== thisFill
    ) {
      return;
    }
    if (!data || data.events.length === 0) {
      truncateUnjoinedPrefix(sessionId, coveredFrom, data?.reached_start === true);
      return;
    }
    setState({
      ...rt.state,
      timelines: mergeEvents(rt.state.timelines, sessionId, data.events),
    });
    if (data.events.some((event) => event.seq <= untilSeq)) return; // joined
    coveredFrom = Math.min(coveredFrom, data.events[0]?.seq ?? coveredFrom);
    if (data.reached_start) {
      // The durable log starts after the kept prefix: that prefix was cleared
      // while this device was away and no longer exists.
      truncateUnjoinedPrefix(sessionId, coveredFrom, true);
      return;
    }
    const next = data.next_before_seq;
    if (next === null || next >= cursor) {
      truncateUnjoinedPrefix(sessionId, coveredFrom, false);
      return;
    }
    cursor = next;
  }
  truncateUnjoinedPrefix(sessionId, coveredFrom, false);
}

/** Drop the part of a timeline that could not be joined to the live tail and
 * point scrollback at the first retained event. */
function truncateUnjoinedPrefix(
  sessionId: string,
  fromSeq: number,
  reachedStart: boolean,
): void {
  const timeline = rt.state.timelines.get(sessionId);
  if (timeline === undefined) return;
  const kept = dropEventsBefore(timeline, fromSeq);
  if (kept === timeline) return;
  completeQuestionPages.delete(sessionId);
  const timelines = new Map(rt.state.timelines);
  timelines.set(sessionId, linkTimeline([...kept], timeline));
  const pagination = new Map(rt.state.pagination);
  pagination.set(sessionId, {
    reachedStart,
    loadingOlder: false,
    beforeSeq: reachedStart ? null : kept[0]?.seq ?? null,
  });
  setState({ ...rt.state, timelines, pagination });
}

/** Drop every cached row before a clear boundary carried by a fresh tail. Clear
 * deletes those rows durably, so no history page can join them again; the
 * snapshot that follows re-seeds pagination from the surviving run. */
export function dropClearedPrefix(sessionId: string, boundarySeq: number): void {
  const timeline = rt.state.timelines.get(sessionId);
  if (timeline === undefined) return;
  const kept = dropEventsBefore(timeline, boundarySeq);
  if (kept === timeline) return;
  // Any gap fill or older-page load still running for the cleared run is stale.
  transcriptEpoch.set(sessionId, (transcriptEpoch.get(sessionId) ?? 0) + 1);
  completeQuestionPages.delete(sessionId);
  const timelines = new Map(rt.state.timelines);
  timelines.set(sessionId, linkTimeline([...kept], timeline));
  const pagination = new Map(rt.state.pagination);
  pagination.delete(sessionId);
  setState({ ...rt.state, timelines, pagination });
  void replica.session(sessionId).discardOlder();
}

export function commitOlderPage(sessionId: string, data: NonNullable<Awaited<ReturnType<typeof fetchHistoryPage>>>): void {
  const timelines = mergeEvents(rt.state.timelines, sessionId, data.events);
  const pagination = new Map(rt.state.pagination);
  pagination.set(sessionId, { reachedStart: data.reached_start, loadingOlder: false, beforeSeq: data.next_before_seq });
  setInteractiveState({ ...rt.state, timelines, pagination });
  // Short service tails can contain only the end of the latest answer.
  // Save the joined tail within the same event and byte caps.
  if ((timelines.get(sessionId)?.length ?? 0) - data.events.length < REPLICA_TAIL_MAX_EVENTS)
    scheduleReplicaTail(sessionId, true);
  keepOlder(sessionId);
}

export function loadOlder(sessionId: string): Promise<boolean> {
  const epoch = transcriptEpoch.get(sessionId) ?? 0;
  const existing = inFlightLoadOlder.get(sessionId);
  if (existing && existing.epoch === epoch) return existing.promise;
  const pg = rt.state.pagination.get(sessionId);
  if (!pg || pg.reachedStart || pg.loadingOlder || pg.beforeSeq === null) return Promise.resolve(false);
  if (sessionId === rt.openedSessionId) rt.ops.prefetch.cancel(sessionId);
  const beforeSeq = pg.beforeSeq;
  const controller = new AbortController();
  // A healthy 64 KiB page can outlast six seconds on a relay. Match the
  // weak-line read budget. Switching sessions still aborts immediately.
  const timeout = globalThis.setTimeout(() => controller.abort("history request timed out"),
    weakLine() ? 30_000 : HISTORY_FETCH_TIMEOUT_MS);
  setPagination(sessionId, { ...pg, loadingOlder: true });
  const promise = (async (): Promise<boolean> => {
    try {
      const data = await keptOlderPage(sessionId, beforeSeq) ??
        await fetchHistoryPage(sessionId, beforeSeq, controller.signal);
      if ((transcriptEpoch.get(sessionId) ?? 0) !== epoch) return false;
      if (controller.signal.aborted || !data) { setPagination(sessionId, { ...pg, loadingOlder: false }); return false; }
      commitOlderPage(sessionId, data);
      return data.reached_start || data.next_before_seq !== beforeSeq || data.events.length > 0;
    } catch {
      if ((transcriptEpoch.get(sessionId) ?? 0) === epoch) setPagination(sessionId, { ...pg, loadingOlder: false });
      return false;
    } finally {
      globalThis.clearTimeout(timeout);
    }
  })();
  const entry = { epoch, controller, promise };
  inFlightLoadOlder.set(sessionId, entry);
  void promise.finally(() => { if (inFlightLoadOlder.get(sessionId) === entry) inFlightLoadOlder.delete(sessionId); });
  return promise;
}

export async function loadPreviousQuestionPage(sessionId: string): Promise<boolean> {
  const pg = rt.state.pagination.get(sessionId);
  if (!pg || pg.reachedStart || pg.loadingOlder || pg.beforeSeq === null) return false;
  const epoch = transcriptEpoch.get(sessionId) ?? 0;
  if (sessionId === rt.openedSessionId) rt.ops.prefetch.cancel(sessionId);
  const beforeSeq = pg.beforeSeq;
  setPagination(sessionId, { ...pg, loadingOlder: true });
  const data = await fetchPreviousQuestionPageVersioned(sessionId, beforeSeq, HISTORY_SCHEMA_VERSION);
  if ((transcriptEpoch.get(sessionId) ?? 0) !== epoch) return false;
  if (!data) {
    setPagination(sessionId, { ...pg, loadingOlder: false });
    return false;
  }
  commitOlderPage(sessionId, data);
  return data.events.length > 0;
}

export async function loadQuestionPage(
  sessionId: string,
  pageId: string,
): Promise<boolean> {
  if (isQuestionPageLoaded(sessionId, pageId)) return true;
  const epoch = transcriptEpoch.get(sessionId) ?? 0;
  const rootSeq = Number(pageId);
  if (!Number.isSafeInteger(rootSeq) || rootSeq < 0) return false;
  if (completeQuestionPages.get(sessionId)?.has(pageId)) return true;
  const data = await fetchQuestionPageVersioned(sessionId, pageId, HISTORY_SCHEMA_VERSION);
  if (!data || (transcriptEpoch.get(sessionId) ?? 0) !== epoch) return false;
  const complete = data.events.some((event) => event.seq === rootSeq);
  if (complete) {
    const pages = completeQuestionPages.get(sessionId) ?? new Set<string>();
    pages.add(pageId);
    completeQuestionPages.set(sessionId, pages);
  }
  // Publish completeness before notifying store subscribers. Page View reads
  // this side cache during the render caused by setState; doing it afterwards
  // left the completed response behind an eternal skeleton until some
  // unrelated state change (most visibly switching sessions) rendered again.
  setState({ ...rt.state, timelines: mergeEvents(rt.state.timelines, sessionId, data.events) });
  return complete;
}

export function isQuestionPageLoaded(sessionId: string, pageId: string): boolean {
  return completeQuestionPages.get(sessionId)?.has(pageId) === true ||
    rt.state.optimisticMessages.get(sessionId)?.some((message) =>
      optimisticQuestionKey(message) === pageId
    ) === true;
}

export function releaseHistoryTail(sessionId: string, retain: number): boolean {
  const timeline = rt.state.timelines.get(sessionId);
  if (!timeline || timeline.length <= retain) return false;
  const retained = retainTimelineState(timeline, retain);
  // Preserve render-item identity across the trim for exactly one derivation.
  // Without this link every surviving row receives a fresh RenderItem object,
  // so React re-runs every visible Markdown tree at once — perceived as a full
  // Conversation flash during a streaming turn. `derive()` consumes and deletes
  // this parent link immediately; the discarded deep history is still
  // collectible after that render (there is no ancestry chain).
  const retainedTimeline = linkTimeline(retained.events, timeline);
  // A retained root event does not prove that the rest of its immutable page
  // survived this timeline trim. Force the next Page View visit through the
  // page endpoint instead of presenting a root-only, falsely non-scrollable
  // answer.
  completeQuestionPages.delete(sessionId);
  const timelines = new Map(rt.state.timelines);
  timelines.set(sessionId, retainedTimeline);
  const pagination = new Map(rt.state.pagination);
  pagination.set(sessionId, {
    reachedStart: false,
    loadingOlder: false,
    beforeSeq: retained.recentStartSeq,
  });
  setState({ ...rt.state, timelines, pagination });
  return true;
}

/** Release deep scrollback only while the reader follows the live edge.
 * Detached readers keep their complete visible window until they return. */
export function releaseFollowedHistory(sessionId: string): boolean {
  const timeline = rt.state.timelines.get(sessionId);
  if (!timeline || timeline.length <= ACTIVE_HISTORY_HIGH_WATER) return false;
  // A raw ACP envelope count is not a visual-row count. Preserve enough event
  // history to keep the latest real rows mounted; otherwise a tool-heavy turn
  // can shrink below one viewport and the auto-fill loader immediately restores
  // the just-trimmed page, creating a permanent trim/load flash loop.
  const retain = retainedEventCountForRows(
    timeline,
    ACTIVE_HISTORY_TAIL,
    ACTIVE_HISTORY_RENDER_ROWS,
  );
  return releaseHistoryTail(sessionId, retain);
}

/** Release deep scrollback after leaving a session. Recent context remains
 * instant; immutable cursor pages can be fetched again if the user scrolls. */
export function releaseInactiveHistory(sessionId: string): void {
  const timeline = rt.state.timelines.get(sessionId);
  if (!timeline || timeline.length <= INACTIVE_HISTORY_TAIL) return;
  releaseHistoryTail(sessionId, INACTIVE_HISTORY_TAIL);
}

function setPagination(
  sessionId: string,
  value: { reachedStart: boolean; loadingOlder: boolean; beforeSeq: number | null },
): void {
  const pagination = new Map(rt.state.pagination);
  pagination.set(sessionId, value);
  setState({ ...rt.state, pagination });
}

function hydrationStamp(sessionId: string) {
  return {
    at: performance.now(), generation: rt.socketGeneration,
    epoch: transcriptEpoch.get(sessionId) ?? 0, gap: snapshotGapFills.get(sessionId) ?? 0,
  };
}

function hydrationIsLive(sessionId: string): boolean {
  return rt.socketReady && rt.state.connected &&
    rt.state.hydrated.has(sessionId) && rt.state.transcriptSources.get(sessionId)?.source === "live";
}

function applyBootstrap(
  bootstrap: SessionBootstrapResponse,
  streamAtRequestStart: number,
  bootstrapGen: number,
  applyConfig: boolean,
): void {
  // The Controller reads this watermark before the transcript rows, so the
  // rows hold every event up to it. Another connection proves nothing here.
  const through = streamAtRequestStart === streamEpoch() ? bootstrap.subagent_state?.watermark_seq ?? 0 : null;
  for (const message of bootstrap.messages) {
    rt.ops.applyBootstrapMessage(message, bootstrapGen, applyConfig, through);
  }
}

export async function hydrateSession(
  sessionId: string,
  replace = false,
  retryAttempt = 0,
  strict = false,
  reuseFresh = false,
): Promise<void> {
  const existing = sessionHydrations.get(sessionId);
  // A tap can open the same session whose speculative read it just aborted.
  if (existing && !replace && !existing.controller.signal.aborted) return existing.promise;
  // Only foreground opens may adopt a completed bootstrap. Recovery callers
  // and explicit retries still contact the Controller.
  if (reuseFresh && !replace && !strict && hydrationIsLive(sessionId) && !rt.ops.needsDraftSource(sessionId) &&
    isFreshHydration(recentHydrations.get(sessionId), hydrationStamp(sessionId))) return;
  recentHydrations.delete(sessionId);
  existing?.controller.abort();
  const scheduledRetry = sessionHydrationRetryTimers.get(sessionId);
  if (scheduledRetry !== undefined) clearTimeout(scheduledRetry);
  sessionHydrationRetryTimers.delete(sessionId);
  const controller = new AbortController();
  setTranscriptSyncState(sessionId, "syncing");
  let timedOut = false;
  const timeout = setTimeout(() => {
    timedOut = true;
    controller.abort();
  }, 30_000);
  const startedAt = performance.now();
  const startedStamp = hydrationStamp(sessionId);
  const startedLive = rt.socketReady && rt.state.connected;
  const bootstrapGen = rt.socketGeneration;
  const streamAtRequestStart = streamEpoch();
  const epochAtRequestStart = transcriptEpoch.get(sessionId) ?? 0;
  const configOptionsRevisionAtRequestStart =
    configOptionsRevisions.get(sessionId) ?? 0;
  const promise = (async (): Promise<void> => {
    let retryableFailure = false;
    let reportedOutcome = false;
    try {
      // The highest seq this device already holds: the Controller then also
      // returns every subagent observed after it, even when terminal.
      const sinceSeq = timelineHighWater(rt.state.timelines.get(sessionId));
      const response = await apiFetch(
        `/api/sessions/${encodeURIComponent(sessionId)}/bootstrap${
          sinceSeq === null ? "" : `?since_seq=${String(sinceSeq)}`
        }`,
        { cache: "no-store", signal: controller.signal },
      );
      if (!response.ok) {
        throw new Error(`session bootstrap failed: ${String(response.status)}`);
      }
      const bootstrap = (await apiFetchJson(response)) as SessionBootstrapResponse;
      if (rt.productSessionAbandoned || controller.signal.aborted) { reportedOutcome = true; networkLoad(sessionId, "bootstrap", startedAt, true, { outcome: "abort", retry_attempt: retryAttempt, since_seq: sinceSeq }); if (strict) throw new Error("Conversation sync was interrupted; nothing was cleared."); return; }
      if ((transcriptEpoch.get(sessionId) ?? 0) !== epochAtRequestStart) {
        reportedOutcome = true; networkLoad(sessionId, "bootstrap", startedAt, true, { outcome: "stale_epoch", retry_attempt: retryAttempt, since_seq: sinceSeq });
        // A live Clear (or eviction) advanced the transcript epoch while this
        // bootstrap was in flight; reject stale pre-clear messages and subagents.
        if (rt.state.connected && (rt.openedSessionId === sessionId || peekedSessions.has(sessionId) || rt.ops.needsDraftSource(sessionId))) {
          void hydrateSession(sessionId, true);
        } else retryableFailure = true;
        if (strict) throw new Error("Conversation sync was interrupted; nothing was cleared.");
        return;
      }
      const applyHydratedConfigOptions = shouldApplyHydratedConfigOptions(
        configOptionsRevisionAtRequestStart,
        configOptionsRevisions.get(sessionId) ?? 0,
      );
      const release = holdStorePresentation();
      try {
        applyBootstrap(bootstrap, streamAtRequestStart, bootstrapGen, applyHydratedConfigOptions);
        if (!bootstrap.messages.some((message) => message.type === "snapshot" && message.session_id === sessionId)) {
          throw new Error("session bootstrap contained no transcript snapshot");
        }
        receiveTaskAcknowledgements(sessionId, bootstrap.task_acknowledgements ?? []);
        // Repair cached subagent rows the bounded tail cannot (I5/I6). A
        // Controller without the contract leaves them as rendered (I7).
        reconcileHydratedSubagents(sessionId, bootstrap);
      } finally {
        release();
      }
      // HTTP 200 is not a source acknowledgement: creation can still be racing,
      // or another terminal may have removed it. Bound retries in both cases.
      retryableFailure = rt.ops.needsDraftSource(sessionId);
      const completedStamp = hydrationStamp(sessionId);
      if (!retryableFailure && startedLive && hydrationIsLive(sessionId) &&
        completedStamp.generation === startedStamp.generation &&
        completedStamp.epoch === startedStamp.epoch && completedStamp.gap === startedStamp.gap) {
        recentHydrations.set(sessionId, completedStamp);
      }
      networkLoad(sessionId, "bootstrap", startedAt, true, { since_seq: sinceSeq, retry_attempt: retryAttempt, message_count: bootstrap.messages.length, needs_draft_source: retryableFailure, outcome: "complete" });
      reportClientLog("info", "transcript_sync_completed", "Session transcript snapshot received", {
        session_id: sessionId, duration_ms: performance.now() - startedAt, retry_attempt: retryAttempt,
      });
    } catch (error) {
      if (timedOut) networkDiagnostic(sessionId, "anomaly.bootstrap_timeout", { retry_attempt: retryAttempt, duration_ms: performance.now() - startedAt }, "anomaly"); else if (!reportedOutcome) networkLoad(sessionId, "bootstrap", startedAt, controller.signal.aborted, { retry_attempt: retryAttempt, outcome: controller.signal.aborted ? "abort" : "error" });
      if (strict) throw error;
      retryableFailure = timedOut || !controller.signal.aborted;
      if (retryableFailure) {
        console.warn("session bootstrap failed", error);
        reportClientLog("warn", "transcript_sync_failed", "Session transcript synchronization needs retry", {
          session_id: sessionId, timed_out: timedOut,
          duration_ms: performance.now() - startedAt, retry_attempt: retryAttempt,
        });
      }
    } finally {
      clearTimeout(timeout);
      if (sessionHydrations.get(sessionId)?.controller === controller) {
        sessionHydrations.delete(sessionId);
        const needsFocusedTranscript = (): boolean =>
          transcriptIsCached(sessionId) && rt.openedSessionId === sessionId &&
          transcriptNeedsHydration(rt.state.hydrated.has(sessionId), rt.state.transcriptSources.get(sessionId)?.source);
        const retryTranscript = needsFocusedTranscript() && rt.state.connected &&
          globalThis.document?.visibilityState !== "hidden";
        const retryDraft = rt.ops.needsDraftSource(sessionId) &&
          retryAttempt < SESSION_HYDRATION_RETRY_DELAYS_MS.length;
        if (retryableFailure) setTranscriptSyncState(sessionId, retryTranscript ? "retrying" : "failed");
        if (retryableFailure && (retryTranscript || retryDraft)) {
          const delay = transcriptRetryDelay(retryAttempt);
          const retry = setTimeout(() => {
            if (sessionHydrationRetryTimers.get(sessionId) !== retry) return;
            sessionHydrationRetryTimers.delete(sessionId);
            if (
              (rt.ops.needsDraftSource(sessionId) && retryAttempt < SESSION_HYDRATION_RETRY_DELAYS_MS.length) ||
              (needsFocusedTranscript() && rt.state.connected && globalThis.document?.visibilityState !== "hidden")
            ) {
              void hydrateSession(sessionId, true, retryAttempt + 1);
            }
          }, delay);
          sessionHydrationRetryTimers.set(sessionId, retry);
        }
        if (retryableFailure && rt.state.connected && rt.ops.needsDraftSource(sessionId) && retryAttempt >= SESSION_HYDRATION_RETRY_DELAYS_MS.length) {
          let newlyFailed = false;
          for (const mutation of qClients.get(sessionId)?.pending() ?? []) {
            if (rt.ops.awaitsDraftSource(sessionId, mutation) && (qStatus.get(mutation.id) ?? "pending") === "pending") {
              qStatus.set(mutation.id, "failed");
              qFailure.set(mutation.id, "Draft source could not be synchronized. Retry when connected.");
              newlyFailed = true;
            }
          }
          rt.ops.commitQueue(sessionId);
          if (newlyFailed) {
            persistHeld(sessionId);
            notify("Draft source could not be synchronized. Retry sending when connected.");
          }
        }
      }
    }
  })();
  sessionHydrations.set(sessionId, { promise, controller });
  return promise;
}

function reconcileHydratedSubagents(sessionId: string, bootstrap: SessionBootstrapResponse): void {
  void reconcileSubagents(sessionId, bootstrap.subagent_state, rt.state.timelines.get(sessionId) ?? [])
    .catch((error: unknown) => console.warn("subagent reconciliation failed", error));
}
