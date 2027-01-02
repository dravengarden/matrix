import type { SyncHandle, TranscriptSource } from "./types";
import type { Inbound } from "../protocol";
import { ForegroundProbe } from "../connectionRecovery.ts";
import { createCurrentTurnRegistry } from "../currentTurnDelivery";
import type { NativeDeliveryReceipt } from "../nativeDeliveryState";
import type { HydrationStamp } from "../hydrationScheduler";
import { onKnownRowsChanged } from "../lastKnownRows";
import { createLivenessWatch } from "../livenessWatch";
import { type DeliveryStatus } from "../localFirstDelivery.ts";
import { type MobileReviewState, mobileReviewMutators } from "../mobileReviewState";
import { reportClientDuration, reportClientLog, startClientSpan } from "../observability";
import { ClientOperations } from "../otelOperations.ts";
import { createOutageTracker } from "../outageTracker";
import { productSyncDatabase as syncDatabase } from "../productSyncDatabase";
import { type Envelope, type SessionMeta } from "../protocol";
import { createReconnectScheduler } from "../reconnectScheduler";
import { createReplica } from "../replica";
import { beginStreamEpoch } from "../streamFold";
import { type SessionActionOwner, waitForSnapshot } from "../sessionActionWait";
import { type AuthoritativeLinkMeta } from "../sessionDelta";
import { EMPTY_SESSION_FOLDERS, type SessionFoldersValue } from "../sessionFolders";
import { createSyncShutdown } from "../syncShutdown";
import { type SyncStatus } from "../syncStatus";
import { transcriptPresentationIntervalMs } from "../transcriptRenderPacing";
import { TRANSCRIPT_SESSION_CACHE_LIMIT, retainTranscriptSessionCache, touchTranscriptSessionCache } from "../transcriptSessionCache";
import { type ReplicatedStore } from "@cowboy/state-sync";
import { useCallback, useRef, useSyncExternalStore } from "react";
import { FOREGROUND_PROBE_MS, type HeldDeliverySummary, LIVENESS_CHECK_MS, NETWORK_ACTION_TIMEOUT_MS, type QValue, type QueuedMessage, STALE_MS, type SessionHydration, type SessionObligations, type State, type SyncEntry, newCmid, qMut } from "./types";

// Typed late-bound bridge for upward cross-module calls (populated once in ../store.ts).
// Using this registry keeps web/src/store/* strictly acyclic.
// biome-ignore lint/suspicious/noExplicitAny: bound with exact implementations in ../store.ts
export interface StoreOps extends Record<string, any> {
  sendWithAck: (
    command: Inbound,
    predicate: (snapshot: State) => boolean,
    label: string,
    prepare?: () => void,
    owner?: SessionActionOwner,
  ) => Promise<void>;
}

export const rt = {
  errorSeq: 0,
  state: ({
  connected: false,
  sessions: [],
  sessionsById: new Map(),
  machines: [],
  usage: null,
  machinesLoaded: false,
  machinesRevision: 0,
  timelines: new Map(),
  hydrated: new Set(),
  pagination: new Map(),
  sessionsLoaded: false,
  configOptions: new Map(),
  // Both populated from the server's `queues` broadcast (on connect + on every
  // change). Start empty; never written locally except by that broadcast.
  queues: new Map(),
  drafts: new Map(),
  optimisticMessages: new Map(),
  titleOverrides: {},
  sessionFolders: EMPTY_SESSION_FOLDERS,
  sessionFoldersReady: false,
  trashedSessions: [],
  trashFolders: EMPTY_SESSION_FOLDERS,
  workspaceOrder: [],
  sidebarUnavailable: { folders: false, order: false },
  mobileReviewStates: {},
  mobileReviewReady: new Set(),
  deletingSessionIds: new Set(),
  sessionsSource: "none",
  transcriptSources: new Map(),
}) as State,
  presentedState: undefined as unknown as State,
  socket: (undefined) as WebSocket | undefined,
  socketReady: false,
  liveBootstrapped: false,
  productSessionAbandoned: false,
  // A 4001 can mean the cookie still exists but its session now requires a
  // Passkey or primary-login step-up. Keep local state mounted and suppress
  // reconnect churn until verification rotates the cookie.
  productSessionPausedForAuth: false,
  openedSessionId: (undefined) as string | undefined,
  transcriptSessionCache: ([]) as string[],
  nextConnectReason: "initial",
  foregroundProbeStartedAt: 0,
  lastForegroundRecoveryAt: 0,
  socketReadyAt: 0,
  visibleSince: 0,
  notifyScheduled: false,
  lastNotifyAt: 0,
  notifyTimer: (undefined) as ReturnType<typeof setTimeout> | undefined,
  notifyFrame: 0,
  presentationHoldCount: 0,
  confirmedActionProbe: 0,
  legacyRecordsInspected: false,
  didHydrate: false,
  openingDataset: false,
  lastAuthActivityAt: 0,
  rawSessions: ([]) as SessionMeta[],
  machinesSource: ("none") as "none" | "replica" | "live",
  retainedReplicaKey: (undefined) as string | undefined,
  lastAuthoritativeLinkMeta: (null) as Map<string, AuthoritativeLinkMeta> | null,
  datasetFenced: false,
  cachedTailSessions: (new Set()) as ReadonlySet<string>,
  obligationsBySession: new Map<string, SessionObligations>(),
  heldDeliveries: ({ key: "", sessions: [] }) as HeldDeliverySummary,
  syncStatus: (undefined) as SyncStatus | undefined,
  /** How old the state was that the service showed with its last ping. */
  stateAgeMs: 0,
  lastEditorInputAt: 0,
  editorComposing: false,
  liveFoldersCache: (null) as { raw: SessionFoldersValue; live: SessionFoldersValue } | null,
  socketGeneration: 0,
  usageRead: (undefined) as Promise<void> | undefined,
  ops: {} as StoreOps,
};
rt.presentedState = rt.state;


export const telemetryOperations = new ClientOperations(
  startClientSpan,
  reportClientDuration,
  () => performance.now(),
  (cmid, milliseconds) => reportClientLog("info", "delivery_confirmed", "Outgoing message confirmed by the Service", {
    mutation_id: cmid,
    duration_ms: milliseconds,
  }),
);

const listeners = new Set<() => void>();

/** Command acknowledgements must observe canonical state even while a sheet
 * or swipe holds React subscribers. Freezing those subscribers is a compositor
 * contract; it must not make `set_config_option` wait out the 10s timeout. */
const canonicalAckListeners = new Set<() => void>();

// Sessions this client created that no `sessions` list has named yet (id →
// creation time). See `listedOrJustCreatedSessions`.
export const unlistedCreatedSessions = new Map<string, number>();

// Authoritative lineage/title observed from a Replace/Fork HTTP response before
// the ordered WebSocket catches up past the earlier pre-placement `api_new_session`
// broadcast. Cleared as soon as the live stream confirms the lineage or a full
// `sessions` snapshot arrives.
export const SEEDED_LINEAGE_TTL_MS = 5_000;
export const seededCreatedLineage = new Map<
  string,
  { continued_from?: string | undefined; forked_from?: string | undefined; seededAt: number }
>();

// A speculative snapshot has no active session follow. Keep its provenance
// until the reader opens it, without retaining anything after eviction.
export const readAheadSources = new WeakSet<TranscriptSource>();

export const recentHydrations = new Map<string, HydrationStamp>();

export const sessionHydrations = new Map<string, SessionHydration>();

export const sessionHydrationRetryTimers = new Map<
  string,
  ReturnType<typeof setTimeout>
>();

// Each live config snapshot advances this revision. HTTP bootstrap is allowed
// to seed the map only if no newer WebSocket snapshot arrived while it was in
// flight; otherwise its stale response can visibly undo a just-selected preset.
export const configOptionsRevisions = new Map<string, number>();

// Live turn liveness, including frames that are dropped from the canonical
// transcript (Codex `terminal_output_delta`). Module-level so a flood of
// exec output does not become extra React state; Transcript's quiet ticker
// reads it on its existing 30s tick and on each store notify.
const sessionTurnActivityAtMs = new Map<string, number>();

export function sessionTurnActivityAt(sessionId: string): number | undefined {
  return sessionTurnActivityAtMs.get(sessionId);
}

export function markSessionTurnActivity(sessionId: string, at = Date.now()): void {
  sessionTurnActivityAtMs.set(sessionId, at);
}

export function transcriptIsCached(sessionId: string): boolean {
  return rt.transcriptSessionCache.includes(sessionId);
}

function evictTranscriptSessions(sessionIds: readonly string[]): void {
  if (sessionIds.length === 0) return;
  const evicted = new Set(sessionIds);
  for (const sessionId of evicted) {
    sessionHydrations.get(sessionId)?.controller.abort();
    sessionHydrations.delete(sessionId);
    recentHydrations.delete(sessionId);
    const retry = sessionHydrationRetryTimers.get(sessionId);
    if (retry !== undefined) clearTimeout(retry);
    sessionHydrationRetryTimers.delete(sessionId);
    completeQuestionPages.delete(sessionId);
    replicaTails.delete(sessionId);
    transcriptEpoch.set(sessionId, (transcriptEpoch.get(sessionId) ?? 0) + 1);
  }

  const timelines = new Map(rt.state.timelines);
  const hydrated = new Set(rt.state.hydrated);
  const pagination = new Map(rt.state.pagination);
  const transcriptSources = new Map(rt.state.transcriptSources);
  let changed = false;
  for (const sessionId of evicted) {
    changed = timelines.delete(sessionId) || changed;
    changed = hydrated.delete(sessionId) || changed;
    changed = pagination.delete(sessionId) || changed;
    changed = transcriptSources.delete(sessionId) || changed;
  }
  if (changed) {
    setState({ ...rt.state, timelines, hydrated, pagination, transcriptSources });
  }
}

// Transcripts shown beside the opened session (a managed call's child in the
// Calls modal). While shown they are pinned in the cache, so live events keep
// applying, and recovered like the opened session; unlike `openSession` they
// never revive the agent or change which session is opened.
export const peekedSessions = new Map<string, number>();

export function ensurePeeked(sessionId: string, refresh = false): void {
  if (rt.productSessionAbandoned || sessionId === rt.openedSessionId) return;
  rt.ops.prefetch.cancel(sessionId);
  touchTranscriptSession(sessionId);
  if (refresh || (!rt.state.hydrated.has(sessionId) && sessionHydrations.get(sessionId)?.controller.signal.aborted !== false)) {
    if (!rt.state.hydrated.has(sessionId)) void rt.ops.restoreReplicaTail(sessionId);
    void rt.ops.hydrateSession(sessionId, refresh);
  }
}

/** Keep one session's transcript loaded and live until the returned release. */
export function peekSession(sessionId: string): () => void {
  peekedSessions.set(sessionId, (peekedSessions.get(sessionId) ?? 0) + 1);
  // A cached conversation may have missed output while the socket was away.
  // Keep painting it, but reconcile every new view with the canonical tail.
  ensurePeeked(sessionId, true);
  let released = false;
  return (): void => {
    if (released) return;
    released = true;
    const remaining = (peekedSessions.get(sessionId) ?? 1) - 1;
    if (remaining > 0) peekedSessions.set(sessionId, remaining);
    else peekedSessions.delete(sessionId);
  };
}

export function touchTranscriptSession(sessionId: string): void {
  // Background prefetch touches this MRU too (see `prefetch`), and an evicted
  // OPENED session never comes back: prefetch excludes the active id, and its
  // snapshots and events are then dropped as uncached, so the transcript stays
  // on its skeleton for good. Pin the opened session out of the victim list.
  const pinned = new Set(peekedSessions.keys());
  if (rt.openedSessionId !== undefined) pinned.add(rt.openedSessionId);
  const update = touchTranscriptSessionCache(
    rt.transcriptSessionCache,
    sessionId,
    TRANSCRIPT_SESSION_CACHE_LIMIT,
    pinned,
  );
  rt.transcriptSessionCache = update.order;
  evictTranscriptSessions(update.evicted);
}

export function dropTranscriptSession(sessionId: string): void {
  rt.transcriptSessionCache = rt.transcriptSessionCache.filter((id) => id !== sessionId);
  evictTranscriptSessions([sessionId]);
}

export function retainTranscriptSessions(valid: ReadonlySet<string>): void {
  const update = retainTranscriptSessionCache(rt.transcriptSessionCache, valid);
  rt.transcriptSessionCache = update.order;
  const removed = new Set(update.evicted);
  for (const sessionId of rt.state.timelines.keys()) {
    if (!valid.has(sessionId)) removed.add(sessionId);
  }
  evictTranscriptSessions([...removed]);
}

// --- Reconnect bookkeeping --------------------------------------------------
// The banner + version-probe + outage/reconnect-flash policy now live in `conn`
// (the shared app-shell connection store). The store just reports socket
// open/close into it and reads back the backoff delay. The only reconnect state
// kept here is the single pending attempt (reconnectScheduler.ts).
export const reconnect = createReconnectScheduler();

export const outage = createOutageTracker();

export const foregroundProbe = new ForegroundProbe(FOREGROUND_PROBE_MS);

export const liveness = createLivenessWatch({ staleMs: STALE_MS, checkMs: LIVENESS_CHECK_MS });

function emit(): void {
  scheduleNotify();
}

/** User gestures must paint from the canonical local state on the current
 * event turn. Streaming ACP traffic stays frame-paced below, but making a
 * freshly submitted message wait behind that cadence creates a blank tap and
 * can leave the row below the visible edge until the first server event. */
export function emitInteractive(): void {
  rt.notifyScheduled = true;
  if (rt.presentationHoldCount === 0) flushNotify();
}

export function flushNotify(): void {
  if (rt.notifyTimer !== undefined) {
    clearTimeout(rt.notifyTimer);
    rt.notifyTimer = undefined;
  }
  if (rt.notifyFrame !== 0) {
    cancelAnimationFrame(rt.notifyFrame);
    rt.notifyFrame = 0;
  }
  if (!rt.notifyScheduled) return;
  // A compositor-owned workspace gesture is presenting one stable raster.
  // Continue reducing canonical state, but do not let any React subscriber
  // mutate the visible tree until the gesture and its settle animation finish.
  if (rt.presentationHoldCount > 0) return;
  rt.notifyScheduled = false;
  rt.presentedState = rt.state;
  rt.lastNotifyAt = performance.now();
  for (const listener of listeners) listener();
}

const activePresentationHolds = new Set<() => void>();

/** Freeze visible store subscribers while canonical websocket state continues
 * reducing. Reference-counted so a gesture that begins during another release
 * window cannot unfreeze the workspace early. Releasing coalesces the entire
 * interval into one latest-snapshot notification. */
export function holdStorePresentation(): () => void {
  const release = (): void => {
    if (!activePresentationHolds.delete(release)) return;
    rt.presentationHoldCount = activePresentationHolds.size;
    if (rt.presentationHoldCount === 0 && rt.notifyScheduled) {
      scheduleNotifyFrame();
    }
  };
  activePresentationHolds.add(release);
  rt.presentationHoldCount = activePresentationHolds.size;
  return release;
}

/** Canonical timeline access for the transcript's post-freeze catch-up. Unlike
 * the React selector snapshot, this is current even while notifications are
 * intentionally held. */
export function canonicalTimeline(sessionId: string): Envelope[] | undefined {
  return rt.state.timelines.get(sessionId);
}

function scheduleNotifyFrame(): void {
  if (rt.notifyFrame !== 0) return;
  if (typeof requestAnimationFrame !== "function") {
    flushNotify();
    return;
  }
  rt.notifyFrame = requestAnimationFrame(() => {
    rt.notifyFrame = 0;
    flushNotify();
  });
}

function scheduleNotify(): void {
  if (rt.notifyScheduled) return;
  rt.notifyScheduled = true;
  if (typeof document !== "undefined" && document.visibilityState === "visible") {
    const remaining = Math.max(
      0,
      transcriptPresentationIntervalMs() - (performance.now() - rt.lastNotifyAt),
    );
    if (remaining === 0) {
      scheduleNotifyFrame();
    } else {
      rt.notifyTimer = setTimeout(() => {
        rt.notifyTimer = undefined;
        scheduleNotifyFrame();
      }, remaining);
    }
  } else {
    rt.notifyTimer = setTimeout(() => {
      rt.notifyTimer = undefined;
      flushNotify();
    }, 1000);
  }
}

function notifyCanonicalAcks(): void {
  for (const listener of canonicalAckListeners) listener();
}

export function setState(next: State): void {
  const previous = rt.state;
  // Canonical transcript updates still publish connectivity, but queue
  // clients only need recounting when delivery projections or readiness change.
  const refresh = previous.connected !== next.connected ||
    previous.queues !== next.queues || previous.drafts !== next.drafts ||
    previous.optimisticMessages !== next.optimisticMessages;
  rt.state = next;
  notifyCanonicalAcks();
  emit();
  rt.ops.publishSyncStatus(refresh);
}

export function setInteractiveState(next: State): void {
  rt.state = next;
  notifyCanonicalAcks();
  emitInteractive();
  rt.ops.publishSyncStatus();
}

/** Resolve a UI mutation only after the authoritative store reflects it.
 * Buttons use this promise for truthful delayed progress: a fast round-trip
 * never shows a spinner, while a slow one stays disabled until the matching
 * broadcast/echo arrives. */
export function waitForState(
  predicate: (snapshot: State) => boolean,
  label: string,
): Promise<void> {
  return waitForSnapshot(() => rt.state, canonicalAckListeners, predicate, label, NETWORK_ACTION_TIMEOUT_MS);
}

const PRESENTATION_HOLD_RESCUE_MS = 1_500;

/** Composer clear must wait for the painted snapshot, not canonical reduce.
 * A drawer/pager hold keeps `presentedState` frozen while IndexedDB already
 * has the overlay, and clearing then leaves a blank hole until the hold ends.
 * If presentation stays frozen past any settle animation while canonical state
 * already reflects the send, release stranded holds and flush instead of
 * rejecting an already-committed prompt after 10 s. */
export function waitForPresentedState(
  predicate: (snapshot: State) => boolean,
  label: string,
  rescueMs = PRESENTATION_HOLD_RESCUE_MS,
): Promise<void> {
  if (predicate(rt.presentedState)) return Promise.resolve();
  const rescueTimer = globalThis.setTimeout(() => {
    if (predicate(rt.presentedState) || !predicate(rt.state)) return;
    if (rt.presentationHoldCount > 0) {
      const released = activePresentationHolds.size;
      activePresentationHolds.clear();
      rt.presentationHoldCount = 0;
      console.warn("released stranded store presentation hold", {
        label,
        heldCount: released,
        rescueMs,
      });
      reportClientLog(
        "warn",
        "delivery_confirmation_delayed",
        "Released stranded store presentation hold",
        {
          connected: isConnected(),
          ...(rt.openedSessionId !== undefined ? { session_id: rt.openedSessionId } : {}),
        },
      );
    }
    rt.notifyScheduled = true;
    flushNotify();
  }, rescueMs);
  return waitForSnapshot(() => rt.presentedState, listeners, predicate, label, NETWORK_ACTION_TIMEOUT_MS)
    .finally(() => {
      globalThis.clearTimeout(rescueTimer);
    });
}

export function acknowledgeActionProbe(nonce: number): boolean {
  if (!foregroundProbe.acknowledge(nonce)) return false;
  rt.confirmedActionProbe++;
  return true;
}

/** Deletions this terminal requested whose execution environment stop is still
 * pending. Only the requesting terminal reports an unconfirmed stop. */
export const closingDeletes = new Set<string>();

export const snapshotGapFills = new Map<string, number>();
/** The last fill that ended. Until then the timeline can have a hole. */
export const closedGaps = new Map<string, number>();

export const inFlightLoadOlder = new Map<string, { epoch: number; controller: AbortController; promise: Promise<boolean> }>();

export const completeQuestionPages = new Map<string, Set<string>>();

export const transcriptEpoch = new Map<string, number>();

/**
 * Surface a client-side notice through the same snackbar the daemon's "error"
 * messages use. `severity` defaults to "error"; pass "warning" for recoverable
 * conditions (e.g. a persisted focus session that no longer exists on reload).
 */
export function notify(message: string, severity: "error" | "warning" | "info" = "error", sessionId?: string, action?: { readonly label: string; readonly run: () => void }): void {
  rt.errorSeq += 1;
  console.warn("cowboy notice:", message);
  setState({ ...rt.state, lastError: { seq: rt.errorSeq, message, severity, ...(sessionId !== undefined ? { sessionId } : {}), ...(action !== undefined ? { action } : {}) } });
}

/** A Machine wait is transient, not an agent failure. Remove only this
 * warning on reconnect/focus change, never a newer unrelated notice. */
export function notifySessionMachineWait(sessionId: string, message: string): () => void {
  const seq = rt.errorSeq + 1;
  notify(message, "warning", sessionId);
  return () => {
    if (rt.state.lastError?.seq !== seq) return;
    const next = { ...rt.state };
    delete next.lastError;
    setState(next);
  };
}

export function isConnected(): boolean {
  return rt.socketReady && rt.socket?.readyState === WebSocket.OPEN;
}

export const syncClients = new Map<string, SyncEntry>();

export const closeProductSync = createSyncShutdown(syncDatabase);

export const syncBase = newCmid();

/** Make this the one live socket. Its events start a new, unproven run. */
export function adoptSocket(ws: WebSocket): void {
  rt.socket = ws;
  rt.socketReady = false;
  beginStreamEpoch();
}

export const replica = createReplica(syncDatabase, {
  onError: (error) => console.warn("replica persistence failed", error),
  onRoom: (gone) => {
    rt.cachedTailSessions = new Set([...rt.cachedTailSessions].filter((id) => !gone.includes(id)));
    for (const listener of cachedTailListeners) listener();
  },
});
onKnownRowsChanged(() => replica.recordKnownRows());

export const replicaTails = new Map<string, readonly Envelope[]>();

export const clearBoundaries = new Map<string, number>();

export function isRemovedSession(sessionId: string): boolean {
  return rt.state.sessionsLoaded && !rt.rawSessions.some((s) => s.id === sessionId) && !unlistedCreatedSessions.has(sessionId);
}

export const cachedTailListeners = new Set<() => void>();

// --- Sync status (docs/offline-first-sync.md §4) ----------------------------
export const syncStatusListeners = new Set<() => void>();

export const mobileReviewClients = new Map<
  string,
  SyncHandle<MobileReviewState, typeof mobileReviewMutators>
>();

/** Whether the live WS is currently open. False the moment it drops (onclose),
 *  true on (re)open — drives the turn-status pill's "Reconnecting…" state. */
export function useConnected(): boolean {
  return useStoreSelector((snapshot) => snapshot.connected);
}

export const qClients = new Map<string, ReplicatedStore<QValue, typeof qMut>>();

export const qLiveGeneration = new Map<string, number>();

/** Sessions whose Controller still has queue rows to store. A message without
 *  a receipt may be one of them, and may still leave. */
export const qSaving = new Set<string>();

export const qStatus = new Map<string, DeliveryStatus>();

// Specific reasons a held delivery cannot proceed (Hub refusal, local storage,
// native turn outcome). Ordinary acknowledgement timeouts have a default
// presentation reason, not a refusal, so transcript recovery can still park.
export const qFailure = new Map<string, string>();

export const draftDispatches = new Set<string>();

// inFlight rows whose transcript bubble was already reconciled by a user-echo.
// Stops commitQueue from resurrecting the same bubble before the queue patch
// confirms the hide mutation.
export const suppressedInFlight = new Set<string>();

// Transcript overlays whose tagged user echo arrived but could not replace them
// yet. The turn's first agent work retires them (see the `event` reducer).
export const echoedOptimisticCmids = new Set<string>();

// A new, locally authored prompt must actually start agent work before an
// earlier failed send is moved out of the live delivery area.
export const recoveryAfterPrompt = new Map<string, readonly string[]>();

export const olderFailedByNewCmid = new Map<string, readonly string[]>();

export const recoveringFailedSends = new Set<string>();

// Transcript sends parked in drafts after their deadline, by original cmid, so
// a late echo can retire the duplicate draft. Tab-local: a reload forgets it.
export const parkedSends = new Map<string, { sessionId: string; draftCmid: string; text: string; attachments: number; blocks: readonly unknown[] }>();

/** A parked send that the agent echoes after all did arrive; drop its draft
 * unless the user already changed it. Tab-local parking state is preferred;
 * without it (a reload, another device) the echoed text must match. */
export const retiringRecoveryDrafts = new Set<string>();

// One restore per session queue, memoized so a user-initiated durable write can
// await exactly the work the lazy creation already started.
export const qRestores = new Map<string, Promise<void>>();

// Presentation starts at the gesture, before dataset discovery or IndexedDB
// restoration. Keep the admission identity until the durable write resolves,
// but stop projecting the preview once the real mutation takes ownership.
export const queuePreviews = new Map<string, Map<string, {
  project: (value: QValue) => QValue;
  row?: QueuedMessage;
  admitted: boolean;
}>>();

// --- Delivery stall watchdogs ----------------------------------------------
//
// `sending` has the acknowledgement timeout below. `pending` is meant to be re-driven by the next
// reconnect, but that replay reads `pendingForSend()`, which skips a mutation
// whose durable admission is still open — so a row committed across a socket
// bounce could be silently dropped by the very resend meant to rescue it and
// then sit on "Waiting for Matrix…" forever on a live socket, with no failure
// chrome and no Retry. `committing` waits on an IndexedDB request, which has no
// timeout of its own. Reconcile one watchdog per stalled mutation from
// `commitQueue`, the single place that already projects every row's status,
// and again whenever connectivity flips.
export const stallTimers = new Map<string, {
  readonly session: string;
  readonly phase: DeliveryStatus;
  readonly timer: ReturnType<typeof setTimeout>;
}>();

// The optimistic CHAT-bubble overlay is projected from the same durable queue
// sync state as drafts and queued prompts. It is keyed by cmid and reconciled
// by the user-echo Envelope (or a wrong-guess queue patch).

// cmid → its pending/timeout timers, so reconcile/retry can clear them. Shared
// by the chat overlay AND the queue path (`armQTimers`).
export const optTimers = new Map<string, {
  readonly session: string;
  readonly owner: "mutation" | "echo";
  check?: ReturnType<typeof setTimeout>;
  fail?: ReturnType<typeof setTimeout>;
}>();

export function clearOptTimers(cmid: string): void {
  const timers = optTimers.get(cmid);
  if (timers?.check !== undefined) clearTimeout(timers.check);
  if (timers?.fail !== undefined) clearTimeout(timers.fail);
  optTimers.delete(cmid);
}

// --- Queue + draft commands -------------------------------------------------
//
// The daemon owns the authoritative state and broadcasts every queue/draft
// change. Content-bearing and destructive user intents are first staged in the
// IndexedDB outbox, then sent and replayed idempotently after reconnect. Bulk
// commands that already wait for an authoritative acknowledgement remain direct.

// The single entry point the composer calls to send a user prompt. The daemon
// dispatches it immediately when idle, else queues it. A prompt with at least
// one attachment is valid even with empty text; otherwise empty text is ignored.
export const currentTurns = createCurrentTurnRegistry();

export const currentTurnRequests = new Map<string, Promise<void>>();

export const qNativeReceipts = new Map<string, NativeDeliveryReceipt>();

export const currentTurnChains = new Map<string, Promise<void>>();

export function subscribe(listener: () => void): () => void {
  if (
    listeners.size === 0 && !rt.socket && !rt.productSessionAbandoned &&
    !rt.productSessionPausedForAuth
  ) rt.ops.connect();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function readPresentedDrafts(sessionId: string): readonly QueuedMessage[] { return rt.presentedState.drafts.get(sessionId) ?? []; }

export function readPresentedTranscriptStatus(sessionId: string) {
  return {
    hydrated: rt.presentedState.hydrated.has(sessionId),
    source: rt.presentedState.transcriptSources.get(sessionId)?.source,
  };
}

export function useStore(): State {
  return useSyncExternalStore(subscribe, () => rt.presentedState);
}

export function currentSessions(): readonly SessionMeta[] {
  return rt.state.sessions;
}

export function currentSessionFolders(): SessionFoldersValue {
  return rt.state.sessionFolders;
}

/** Subscribe to one stable slice instead of re-rendering for every unrelated
 * store mutation. `getSnapshot` keeps the previous reference when the selected
 * value passes the supplied equality check, as required by
 * `useSyncExternalStore`; existing callers retain `Object.is` semantics. */
export function useStoreSelector<T>(
  selector: (snapshot: State) => T,
  equal: (previous: T, next: T) => boolean = Object.is,
): T {
  const selectorRef = useRef(selector);
  selectorRef.current = selector;
  const equalRef = useRef(equal);
  equalRef.current = equal;
  const cacheRef = useRef<{ value: T } | undefined>(undefined);
  const getSnapshot = useCallback((): T => {
    const next = selectorRef.current(rt.presentedState);
    if (cacheRef.current && equalRef.current(cacheRef.current.value, next)) {
      return cacheRef.current.value;
    }
    cacheRef.current = { value: next };
    return next;
  }, []);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
