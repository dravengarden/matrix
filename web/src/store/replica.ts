import { openingTail } from "./openingTail";
import { isUiResponsePending } from "../stallContext";
import { isUiTelemetryBusy } from "../uiTelemetry";
import { recordActionFailure } from "../clientFailure";
import type { OtlpSignalCode } from "../signalCodes.generated";
import { deferredReceipt, type DeferredReceipt } from "../deferredReceipt";
import { networkLoad } from "../networkUiTelemetry";
import { createAuthoredSendGate } from "../authoredSendGate";
import { forgetSessionAuthority } from "../backgroundTasks";
import { dropEventsBefore } from "../canonicalTimeline";
import { draftsDurable, getDraft } from "../draftStore";
import { createPrefetchRunner, prefetchCandidates } from "../hydrationScheduler";
import { projectMachineOccupancy } from "../machineState";
import { type NativeDeliveryState, nativeDeliveryReason } from "../nativeDeliveryState";
import { restoreKnownRows } from "../lastKnownRows";
import { reportClientLog } from "../observability";
import { pendingEditsDurable } from "../pendingEditStore";
import { type ProductSyncScope, productSyncDatabase as syncDatabase } from "../productSyncDatabase";
import { type ReplicaTail } from "../replica";
import { replicaTailConflicts, trimReplicaTail } from "../replicaTail";
import { sessionActionSnapshot } from "../sessionActionWait";
import { type OrderList, type TitleMap } from "../sessionDerivation";
import { EMPTY_SESSION_FOLDERS, type SessionFoldersValue, sessionFolderMutators } from "../sessionFolders";
import { mergeEvents } from "../storeTimeline";
import { type SyncStatus, type SyncStatusInput, deriveSyncStatus } from "../syncStatus";
import { canPrefetchTranscriptSession, TRANSCRIPT_SESSION_CACHE_LIMIT } from "../transcriptSessionCache";
import { editorHoldsUpdate } from "../updateIdleGate";
import { type ArgsOf, type ClientSnapshot, type LocalPersistence, type Mutators, replicatedStore, snapshotPatch } from "@cowboy/state-sync";
import { IdbPersistenceError } from "@cowboy/state-sync-idb";
import { useSyncExternalStore } from "react";
import { type HeldDeliverySummary, NO_OBLIGATIONS, type QValue, type QueuedMessage, type SessionObligations, type State, type TranscriptSource, newCmid, orderMutators, titleMutators } from "./types";
import { cachedTailListeners, clearBoundaries, clearOptTimers, completeQuestionPages, emitInteractive, isRemovedSession, liveness, notify, outage, peekedSessions, qClients, qFailure, qNativeReceipts, qStatus, reconnect, replica, replicaTails, rt, sessionHydrations, setInteractiveState, setState, syncBase, syncClients, syncStatusListeners, touchTranscriptSession, transcriptEpoch, transcriptIsCached } from "./state";

export function withoutReplicaSyncedAt(current: State): Omit<State, "replicaSyncedAt"> {
  const { replicaSyncedAt: _replicaSyncedAt, ...rest } = current;
  return rest;
}

/** Paint the last known session list, machines and (through `openSession`)
 * the active transcript before the Hub answers. A live broadcast that arrives
 * first wins; the replica never overwrites live state. */
export async function hydrateReplica(layoutRestored: Promise<unknown>): Promise<void> {
  const started = performance.now();
  void replica.listTailSessions().then((ids) => {
    if (!rt.productSessionAbandoned && ids.length > 0) {
      setCachedTailSessions(new Set([...rt.cachedTailSessions, ...ids]));
    }
  });
  const [sessionsResult, machinesResult] = await Promise.allSettled([
    replica.loadSessions(),
    replica.loadMachines(),
    layoutRestored,
  ]);
  networkLoad(undefined, "replica", started, sessionsResult.status === "fulfilled" && machinesResult.status === "fulfilled", { kind: "index", hit: sessionsResult.status === "fulfilled" && sessionsResult.value !== null });
  if (rt.productSessionAbandoned) return;
  if (
    sessionsResult.status === "fulfilled" && sessionsResult.value !== null &&
    rt.state.sessionsSource === "none"
  ) {
    rt.rawSessions = [...sessionsResult.value.sessions];
    restoreKnownRows(sessionsResult.value.known);
    setState({
      ...rt.state,
      sessionsLoaded: true,
      sessionsSource: "replica",
      replicaSyncedAt: sessionsResult.value.receivedAt,
    });
    outage.restoreLastLive(sessionsResult.value.receivedAt);
    rt.ops.commitSessions();
  }
  if (
    machinesResult.status === "fulfilled" && machinesResult.value !== null &&
    !rt.state.machinesLoaded
  ) {
    rt.machinesSource = "replica";
    setState({
      ...rt.state,
      machines: projectMachineOccupancy(machinesResult.value.machines, rt.state.sessions),
      machinesLoaded: true,
      machinesRevision: machinesResult.value.revision,
    });
  }
  publishSyncStatus();
}

/** Restore a session's cached tail when nothing live is known yet. Runs when
 * a session is opened; the HTTP bootstrap then merges by seq on top. */
export async function restoreReplicaTail(sessionId: string): Promise<void> {
  if (rt.state.hydrated.has(sessionId)) return;
  const started = performance.now();
  const epoch = transcriptEpoch.get(sessionId) ?? 0;
  const tail = await openingTail(sessionId, epoch).catch(error => { networkLoad(sessionId, "replica", started, false, { kind: "tail" }); throw error; });
  if (
    tail === null || rt.productSessionAbandoned || rt.state.hydrated.has(sessionId) ||
    !transcriptIsCached(sessionId) || (transcriptEpoch.get(sessionId) ?? 0) !== epoch
  ) { networkLoad(sessionId, "replica", started, true, { kind: "tail", hit: tail !== null, conflict: false, event_count: tail?.events.length ?? 0 }); return; }
  const clearedBefore = clearBoundaries.get(sessionId);
  const tailEvents = clearedBefore === undefined
    ? tail.events
    : dropEventsBefore(tail.events, clearedBefore);
  if (clearedBefore !== undefined && tailEvents.length === 0) { networkLoad(sessionId, "replica", started, true, { kind: "tail", hit: true, conflict: false, event_count: 0 }); return; }
  const existing = rt.state.timelines.get(sessionId) ?? [];
  // Live events may already have arrived for this session. A cached tail that
  // disagrees with them belongs to another epoch and is simply skipped.
  if (existing.length > 0 && replicaTailConflicts(tailEvents, existing)) { networkLoad(sessionId, "replica", started, true, {kind: "tail", hit: true, conflict: true, event_count: tailEvents.length}); return; }
  networkLoad(sessionId, "replica", started, true, { kind: "tail", hit: true, conflict: false, event_count: tailEvents.length });
  const timelines = mergeEvents(rt.state.timelines, sessionId, [...tailEvents]);
  const hydrated = new Set(rt.state.hydrated).add(sessionId);
  const pagination = rt.state.pagination.has(sessionId)
    ? rt.state.pagination
    : new Map(rt.state.pagination).set(sessionId, {
      reachedStart: tail.reachedStart,
      loadingOlder: false,
      beforeSeq: tailEvents[0]?.seq ?? null,
    });
  const configOptions = tail.configOptions !== undefined && !rt.state.configOptions.has(sessionId)
    ? new Map(rt.state.configOptions).set(sessionId, [...tail.configOptions])
    : rt.state.configOptions;
  const transcriptSources = new Map(rt.state.transcriptSources).set(sessionId, {
    source: "replica",
    syncedAt: tail.receivedAt,
  });
  replicaTails.set(sessionId, [...tailEvents]);
  const publish = rt.openedSessionId === sessionId ? setInteractiveState : setState;
  publish({ ...rt.state, timelines, hydrated, pagination, configOptions, transcriptSources });
}

export function discardReplicaTimeline(sessionId: string): void {
  forgetSessionAuthority(sessionId);
  replicaTails.delete(sessionId);
  transcriptEpoch.set(sessionId, (transcriptEpoch.get(sessionId) ?? 0) + 1);
  completeQuestionPages.delete(sessionId);
  const timelines = new Map(rt.state.timelines);
  timelines.delete(sessionId);
  const hydrated = new Set(rt.state.hydrated);
  hydrated.delete(sessionId);
  const pagination = new Map(rt.state.pagination);
  pagination.delete(sessionId);
  const transcriptSources = new Map(rt.state.transcriptSources);
  transcriptSources.delete(sessionId);
  setState({ ...rt.state, timelines, hydrated, pagination, transcriptSources });
}

export function setTranscriptSyncState(sessionId: string, syncState: "syncing" | "retrying" | "failed"): void {
  const source = rt.state.transcriptSources.get(sessionId);
  if (source?.source !== "replica" || source.syncState === syncState) return;
  setState({ ...rt.state, transcriptSources: new Map(rt.state.transcriptSources).set(sessionId, { ...source, syncState }) });
}

export function markTranscriptLive(
  sources: Map<string, TranscriptSource>,
  sessionId: string,
): Map<string, TranscriptSource> {
  if (sources.get(sessionId)?.source === "live") return sources;
  return new Map(sources).set(sessionId, { source: "live", syncedAt: Date.now() });
}

function buildReplicaTail(sessionId: string): ReplicaTail | null {
  if (
    !rt.state.hydrated.has(sessionId) ||
    rt.state.transcriptSources.get(sessionId)?.source !== "live"
  ) return null;
  const timeline = rt.state.timelines.get(sessionId);
  if (timeline === undefined) return null;
  const events = trimReplicaTail(timeline);
  const pagination = rt.state.pagination.get(sessionId);
  const configOptions = rt.state.configOptions.get(sessionId);
  return {
    receivedAt: Date.now(),
    lastSeq: events[events.length - 1]?.seq ?? 0,
    reachedStart: pagination?.reachedStart === true && events.length === timeline.length,
    events,
    ...(configOptions !== undefined ? { configOptions } : {}),
  };
}

export function scheduleReplicaTail(sessionId: string, immediate: boolean): void {
  if (rt.productSessionAbandoned || !transcriptIsCached(sessionId)) return;
  replica.session(sessionId).scheduleTail(() => buildReplicaTail(sessionId), { immediate: immediate && sessionId === rt.openedSessionId });
  if (
    rt.state.hydrated.has(sessionId) &&
    rt.state.transcriptSources.get(sessionId)?.source === "live"
  ) noteCachedTail(sessionId);
}

async function retainReplicaWithOutboxGuard(valid: ReadonlySet<string>): Promise<void> {
  // Check live membership and delete settled delivery records atomically in
  // ONE readwrite transaction gated on the durable :queue record.
  await replica.retainSessions(valid, {
    retireDelivery: async (sessionId) => {
      if (isRemovedSession(sessionId)) await syncDatabase.retireDeliveryIfSettled(sessionId);
    },
  });
}

export function queueOutboxPersistence(sessionId: string): LocalPersistence<ClientSnapshot<QValue>> {
  const outbox = syncDatabase.outbox<QValue>({ kind: "session", session: sessionId, state: "queue" });
  return {
    ...outbox,
    save: async (snapshot): Promise<void> => {
      await outbox.save(snapshot);
      if (snapshot.pending.length === 0 && isRemovedSession(sessionId)) void retireRemovedDelivery(sessionId);
    },
  };
}

async function retireRemovedDelivery(sessionId: string): Promise<void> {
  if (!rt.productSessionAbandoned && isRemovedSession(sessionId)) await syncDatabase.retireDeliveryIfSettled(sessionId);
}

export function dropReplicaSession(sessionId: string): void {
  rt.retainedReplicaKey = undefined;
  // Evict the transcript tail immediately; retire the delivery record as soon
  // as no durable outbox mutations remain for a removed session.
  void replica.session(sessionId).discardTail();
  void retireRemovedDelivery(sessionId);
  if (rt.cachedTailSessions.has(sessionId)) {
    const next = new Set(rt.cachedTailSessions);
    next.delete(sessionId);
    setCachedTailSessions(next);
  }
}

export function retainReplicaSessions(valid: ReadonlySet<string>): void {
  const key = [...valid].sort().join("\n");
  if (key === rt.retainedReplicaKey) return;
  rt.retainedReplicaKey = key;
  void retainReplicaWithOutboxGuard(valid);
  if ([...rt.cachedTailSessions].some((id) => !valid.has(id))) {
    setCachedTailSessions(new Set([...rt.cachedTailSessions].filter((id) => valid.has(id))));
  }
}

function setCachedTailSessions(next: ReadonlySet<string>): void {
  rt.cachedTailSessions = next;
  for (const listener of cachedTailListeners) listener();
}

function noteCachedTail(sessionId: string): void {
  if (rt.cachedTailSessions.has(sessionId)) return;
  setCachedTailSessions(new Set([...rt.cachedTailSessions, sessionId]));
}

function subscribeCachedTails(listener: () => void): () => void {
  cachedTailListeners.add(listener);
  return () => {
    cachedTailListeners.delete(listener);
  };
}

export function useSessionTailCached(sessionId: string): boolean {
  const snapshot = () => rt.cachedTailSessions.has(sessionId);
  return useSyncExternalStore(subscribeCachedTails, snapshot, snapshot);
}

export function useCachedTailSessions(): ReadonlySet<string> {
  return useSyncExternalStore(
    subscribeCachedTails,
    () => rt.cachedTailSessions,
    () => rt.cachedTailSessions,
  );
}

// --- Background tail prefetch (docs/offline-first-sync.md §3, P2) ----------
// After the opened session's bootstrap settles, fetch the tails of busy
// sessions and the transcript MRU so a switch, or a later offline open, paints
// from cache. A weak connection has only one spare read, while idle.
const weakLine = (): boolean =>
  (globalThis as { matrixWeakLine?: () => boolean }).matrixWeakLine?.() === true;
const speculative = new Map<string, AbortController>();
let quietAt = 0;
function pauseAhead(): void {
  if (!weakLine()) return;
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
    if (sessionHydrations.has(sessionId) || deferPrefetch() || !rt.state.sessions.some((session) => session.id === sessionId)) return Promise.resolve();
    touchTranscriptSession(sessionId);
    const reading = rt.ops.hydrateSession(sessionId);
    const controller = sessionHydrations.get(sessionId)?.controller;
    if (controller) speculative.set(sessionId, controller);
    return reading.finally(() => speculative.delete(sessionId));
  },
  abort: (sessionId): void => {
    // A foreground replacement or an open child panel owns its own read.
    if (!peekedSessions.has(sessionId)) speculative.get(sessionId)?.abort();
  },
});

let quietPrefetch: ReturnType<typeof setTimeout> | undefined;
function deferPrefetch(): boolean {
  // The open conversation still fills its screen, one page after another.
  const open = rt.openedSessionId === undefined ? undefined : rt.state.pagination.get(rt.openedSessionId);
  if (open?.loadingOlder === true) quietAt = Math.max(quietAt, performance.now() + 600);
  const waiting = weakLine() && (performance.now() < quietAt || isUiResponsePending() ||
    globalThis.document?.visibilityState === "hidden" ||
    (rt.openedSessionId !== undefined && sessionHydrations.has(rt.openedSessionId)));
  if (!isUiTelemetryBusy() && !waiting) return false;
  quietPrefetch ??= setTimeout(() => {
    quietPrefetch = undefined;
    schedulePrefetchAfterActive();
  }, 500);
  return true;
}

export function schedulePrefetch(): void {
  if (
    !rt.liveBootstrapped || !rt.state.connected || rt.productSessionAbandoned ||
    !rt.state.sessionsLoaded || globalThis.document?.visibilityState === "hidden" || deferPrefetch()
  ) return;
  prefetch.schedule(prefetchCandidates({
    sessions: rt.state.sessions,
    activeId: rt.openedSessionId,
    recent: rt.transcriptSessionCache,
    hydrated: rt.state.hydrated,
    stored: rt.cachedTailSessions,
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
    !rt.liveBootstrapped || !rt.state.connected || rt.productSessionAbandoned ||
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

// --- Held deliveries -------------------------------------------------------
// A row the user left unsent after a timeout must stay that way across a
// reload. The outbox keeps the mutation; this record keeps the decision.
export function persistHeld(sessionId: string): void {
  const client = qClients.get(sessionId);
  if (client === undefined || rt.productSessionAbandoned) return;
  const held = client.pending().map((mutation) => mutation.id)
    .filter((id) => qStatus.get(id) === "failed");
  if (held.length === 0 && client.pending().length === 0 && isRemovedSession(sessionId)) {
    void retireRemovedDelivery(sessionId);
    return;
  }
  const nativeReceipts = Object.fromEntries(held.flatMap((id) => {
    const outcome = qNativeReceipts.get(id);
    return outcome === undefined ? [] : [[id, outcome]];
  }));
  void replica.session(sessionId).saveDelivery({
    held, ...(Object.keys(nativeReceipts).length ? { nativeReceipts } : {}),
  });
}

export async function restoreHeld(sessionId: string): Promise<readonly string[]> {
  const delivery = await replica.session(sessionId).loadDelivery();
  if (delivery === null || rt.productSessionAbandoned) return [];
  for (const id of delivery.held) {
    if (!qStatus.has(id)) {
      qStatus.set(id, "failed");
      const outcome = delivery.nativeReceipts?.[id];
      if (outcome !== undefined) qNativeReceipts.set(id, outcome);
    }
  }
  return delivery.held;
}

export function forgetSettledHeld(sessionId: string, held: readonly string[]): void {
  const pending = new Set((qClients.get(sessionId)?.pending() ?? []).map((mutation) => mutation.id));
  for (const id of held) {
    if (!pending.has(id) && qStatus.get(id) === "failed") {
      qStatus.delete(id);
      qFailure.delete(id);
      qNativeReceipts.delete(id);
      clearOptTimers(id);
    }
  }
}

/** Recount every session's obligations; per-session identity survives when
 * the counts did not change, so row subscribers do not re-render. */
function refreshObligations(): boolean {
  const next = new Map<string, SessionObligations>();
  const heldSessions: { id: string; ids: string[] }[] = [];
  let changed = false;
  for (const [sessionId, client] of qClients) {
    let pending = 0;
    let held = 0;
    const heldIds: string[] = [];
    for (const mutation of client.pending()) {
      if (qStatus.get(mutation.id) === "failed") {
        held += 1;
        heldIds.push(mutation.id);
      } else pending += 1;
    }
    if (heldIds.length > 0) heldSessions.push({ id: sessionId, ids: heldIds.sort() });
    if (pending + held === 0) continue;
    const previous = rt.obligationsBySession.get(sessionId);
    if (previous !== undefined && previous.pending === pending && previous.held === held) {
      next.set(sessionId, previous);
    } else {
      next.set(sessionId, { pending, held });
      changed = true;
    }
  }
  if (next.size !== rt.obligationsBySession.size) changed = true;
  rt.obligationsBySession = next;
  heldSessions.sort((left, right) => left.id.localeCompare(right.id));
  const key = heldSessions.map((entry) => `${entry.id}:${entry.ids.join(",")}`).join("\n");
  if (key !== rt.heldDeliveries.key) {
    rt.heldDeliveries = { key, sessions: heldSessions };
    changed = true;
  }
  return changed;
}

/** Which sessions hold rows that need the user, for the attention surfaces. */
export function useHeldDeliveries(): HeldDeliverySummary {
  return useSyncExternalStore(subscribeSyncStatus, () => rt.heldDeliveries, () => rt.heldDeliveries);
}

/** Device-local obligations for the session badge's review sheet. */
export interface HeldDeliveryDetail extends NativeDeliveryState {
  id: string;
  text: string;
  attachments: number;
  canSaveDraft: boolean;
  failure?: string;
}

export function heldDeliveryDetails(sessionId: string): readonly HeldDeliveryDetail[] {
  return (qClients.get(sessionId)?.pending() ?? []).filter((mutation) =>
    qStatus.get(mutation.id) === "failed"
  ).map((mutation) => {
    const row = (mutation.args as { row?: QueuedMessage }).row;
    const nativeReceipt = qNativeReceipts.get(mutation.id);
    const native: NativeDeliveryState = row?.currentTurn
      ? { currentTurn: true, ...(nativeReceipt !== undefined ? { nativeReceipt } : {}), ...(row.nativeConsumeSource ? { nativeConsumeSource: row.nativeConsumeSource } : {}) }
      : {};
    const failure = qFailure.get(mutation.id) ?? nativeDeliveryReason(native);
    return {
      id: mutation.id,
      text: row?.text ?? "",
      attachments: row?.attachments.length ?? 0,
      canSaveDraft: row !== undefined && row.nativeConsumeSource === undefined,
      ...native,
      ...(failure !== undefined ? { failure } : {}),
    };
  });
}

/** Save the original before retiring the retry record; never resubmit it. */
export async function saveHeldDeliveryAsDraft(sessionId: string, id: string): Promise<void> {
  const pending = qClients.get(sessionId)?.pending().find((mutation) => mutation.id === id);
  if (pending === undefined || (pending.args as { row?: QueuedMessage }).row === undefined) return;
  const saved = await rt.ops.saveRecoveredSendAsDraft(sessionId, id, true);
  if (!saved && qClients.get(sessionId)?.pending().some((mutation) => mutation.id === id)) {
    throw new Error("The retained message has not been saved to Drafts.");
  }
}

const authoredSendGate = createAuthoredSendGate({
  hydrate: async (sessionId) => { await rt.ops.durableQueue(sessionId); },
  pending: (sessionId) => (qClients.get(sessionId)?.pending() ?? []).map((mutation) => {
    const row = (mutation.args as { row?: QueuedMessage }).row;
    return {
      id: mutation.id,
      authored: row !== undefined,
      held: qStatus.get(mutation.id) === "failed",
      ...(row?.cmid !== undefined ? { sourceCmid: row.cmid } : {}),
    };
  }),
});

export const hasPendingPriorSends = authoredSendGate.hasPending;

export const prepareAuthoredSend: typeof authoredSendGate.prepare = (...args) => {
  if (sessionActionSnapshot()) return Promise.reject(new Error("Finish or cancel the pending session action before sending."));
  return authoredSendGate.prepare(...args);
};

function outboxSummary(): SyncStatusInput["outbox"] {
  let pending = 0;
  let held = 0;
  const sessions: string[] = [];
  for (const [sessionId, obligations] of rt.obligationsBySession) {
    sessions.push(sessionId);
    pending += obligations.pending;
    held += obligations.held;
  }
  return { pending, held, sessions };
}

export function useSessionObligations(sessionId: string): SessionObligations {
  return useSyncExternalStore(
    subscribeSyncStatus,
    () => rt.obligationsBySession.get(sessionId) ?? NO_OBLIGATIONS,
    () => NO_OBLIGATIONS,
  );
}

function syncStatusInput(): SyncStatusInput {
  const open = rt.socket !== undefined && rt.socket.readyState === WebSocket.OPEN;
  const capacity = rt.state.activeCapacity;
  return {
    connected: rt.state.connected,
    socket: rt.socket === undefined ? "none" : open ? "open" : "connecting",
    online: globalThis.navigator?.onLine ?? true,
    attempts: outage.failures,
    ...(reconnect.retryAt !== undefined ? { retryAt: reconnect.retryAt } : {}),
    ...(capacity !== undefined ? { capacity: capacity.status } : {}),
    ...(capacity?.position !== undefined && capacity.position !== null ? { position: capacity.position } : {}),
    pausedForAuth: rt.productSessionPausedForAuth,
    fenced: rt.datasetFenced,
    silenceMs: open && liveness.lastMessageAt > 0 ? Math.max(0, Date.now() - liveness.lastMessageAt) : 0,
    ...(outage.lastLiveAt !== undefined ? { lastLiveAt: outage.lastLiveAt } : {}),
    outbox: outboxSummary(),
    updateReady: false,
  };
}

function currentSyncStatus(): SyncStatus {
  rt.syncStatus ??= deriveSyncStatus(syncStatusInput(), undefined, Date.now());
  return rt.syncStatus;
}

export function publishSyncStatus(refresh: boolean | Event = true): void {
  const obligationsChanged = refresh !== false && refreshObligations();
  const next = deriveSyncStatus(syncStatusInput(), rt.syncStatus, Date.now());
  if (next === rt.syncStatus && !obligationsChanged) return;
  rt.syncStatus = next;
  for (const listener of syncStatusListeners) listener();
}

function subscribeSyncStatus(listener: () => void): () => void {
  syncStatusListeners.add(listener);
  return () => {
    syncStatusListeners.delete(listener);
  };
}

/** One connectivity/sync status for every surface. Subscribing here never
 * opens the product socket; the app's store subscription owns that. */
export function useSyncStatus(): SyncStatus {
  return useSyncExternalStore(subscribeSyncStatus, currentSyncStatus, currentSyncStatus);
}

/** Whether the Hub is live, for list rows: every other phase looks the same
 * there, so a reconnect that walks through several renders a row twice at
 * most. `watch: false` rows never render for it. */
export function useSyncLive(watch = true): boolean {
  const snapshot = () => !watch || currentSyncStatus().phase === "live";
  return useSyncExternalStore(subscribeSyncStatus, snapshot, snapshot);
}

export function getSyncStatus(): SyncStatus {
  return currentSyncStatus();
}

/** Whether a client update may be applied right now without interrupting the
 * user (docs/offline-first-sync.md §Update policy). */
export function canApplyUpdateNow(): boolean {
  for (const status of qStatus.values()) {
    if (status === "committing" || status === "sending") return false;
  }
  if (rt.openedSessionId !== undefined) {
    const active = rt.state.sessions.find((session) => session.id === rt.openedSessionId);
    if (active?.status === "busy" || active?.status === "starting") return false;
    const draft = getDraft(rt.openedSessionId);
    if (draft.text.trim() !== "" || draft.attachments.length > 0) return false;
  }
  // A reload must find every draft on disk. Attachment bytes reach the
  // database asynchronously; a page replaced before they land comes back
  // without the pasted images.
  if (!pendingEditsDurable() || !draftsDurable()) return false;
  return !editorHoldsUpdate({
    focusedEditable: acceptsText(globalThis.document?.activeElement),
    windowFocused: globalThis.document?.hasFocus() === true,
    composing: rt.editorComposing,
    sinceInputMs: Date.now() - rt.lastEditorInputAt,
  });
}

export function acceptsText(target: unknown): boolean {
  return target instanceof HTMLElement && (
    target.isContentEditable || target.tagName === "TEXTAREA" ||
    target.tagName === "INPUT"
  );
}

/** One report for a local sync-storage failure. The IndexedDB code is what
 * separates a boot race from a permanently fenced record, so it reaches both
 * the telemetry log and the notification a reader can read back to us. */
export function reportSyncStorageFailure(
  event: OtlpSignalCode,
  syncState: string,
  operation: string,
  error: unknown,
): string {
  const code = error instanceof IdbPersistenceError ? error.code : "";
  reportClientLog("warn", event, error, {
    sync_state: syncState,
    operation,
    error_name: error instanceof Error ? error.name : typeof error,
    error_code: code,
    native_error_name: error instanceof IdbPersistenceError ? error.nativeErrorName : "",
  });
  return code === "" ? "" : ` (${code})`;
}

/** Wire one synced state to the generic channel via the shared op-based tier
 *  (`replicatedStore`): instant optimistic mutate (auto-sent), patch fold,
 *  resend-on-reconnect, and an IndexedDB durable outbox. `onChange` = re-derive
 *  the session list, so mutate / patch / hydrate all re-render for free. */
export function registerSync<T, M extends Mutators<T>>(
  syncState: string,
  datasetScope: ProductSyncScope,
  mutators: M,
  initial: T,
  onChange: () => void = () => rt.ops.commitSessions(),
): { base: () => T; view: () => T; ready: () => boolean; pending: () => number; mutate: <K extends keyof M & string>(name: K, args: ArgsOf<T, M, K>) => void; mutateAcknowledged: <K extends keyof M & string>(name: K, args: ArgsOf<T, M, K>) => Promise<void> } {
  if (rt.productSessionAbandoned) throw new Error("product sync owner is closed");
  const previews = new Map<string, (value: T) => T>();
  const receipts = new Map<string, DeferredReceipt>();
  const rejecting = new Set<string>();
  let ready = false;
  const local = syncDatabase.outbox<T>(datasetScope);
  const store = replicatedStore<T, M>({
    clientId: `${syncBase}:${syncState}`,
    mutators,
    initial,
    send: (m): void => {
      rt.ops.send({ type: "sync", state: syncState, id: m.id, name: m.name, args: m.args });
    },
    onChange: () => {
      for (const mutation of store.pending()) previews.delete(mutation.id);
      onChange();
    },
    // Instant-load + durable outbox: cache {base, pending} to IndexedDB. On
    // reload we hydrate this alongside the socket (see connect()), so the
    // last-known title/order paint immediately; the first server patch arrives
    // as a forced resync and overwrites stale base, while any unconfirmed
    // mutation re-sends. Each transaction merges only this client's mutation
    // delta into the shared outbox; a peer's pending additions/removals survive.
    local: {
      ...local,
      acceptLoadedSnapshot: (value) => {
        local.acceptLoadedSnapshot?.(value);
        if (value !== null) ready = true;
      },
    },
  });
  syncClients.set(syncState, {
    applyPatch: (version, value, confirmed, resync): void => {
      ready = true;
      store.applyPatch(snapshotPatch(version, value as T, confirmed), { force: resync });
      for (const id of confirmed) {
        receipts.get(id)?.resolve();
        receipts.delete(id);
      }
    },
    reject: (id, message) => {
      if (rejecting.has(id)) return true;
      // The server cannot store any order now. The "error" beside this refusal says
      // so; keeping the mutation would show an order that is gone after a reload.
      if (syncState === "order" || syncState === "workspace-order") {
        if (!store.pending().some((mutation) => mutation.id === id && mutation.name === "reorder")) return false;
        rejecting.add(id);
        void store.confirmDurably([id]).catch((error: unknown) => {
          reportSyncStorageFailure("sync_durable_write_failed", syncState, "reorder", error);
        }).finally(() => {
          rejecting.delete(id);
        });
        return true;
      }
      if (syncState !== "title" && syncState !== "folders") return false;
      const receipt = receipts.get(id);
      if (!receipt) return false; // no mounted recovery owner: retain the durable intent
      if (!store.pending().some((mutation) => mutation.id === id && mutation.name === "rename")) return false;
      // An addressed rejection is definitive, unlike a timeout or a generic
      // server error. Retire just its mutation, then paint the rebased title.
      rejecting.add(id);
      recordActionFailure("rename", "ack", "refused");
      void store.confirmDurably([id]).then(() => {
        receipt?.reject(new Error(message));
      }, (error: unknown) => {
        receipt?.reject(error);
      }).finally(() => {
        receipts.delete(id);
        rejecting.delete(id);
      });
      return true;
    },
    resend: (): void => {
      store.resend();
    },
    hydrate: (): Promise<void> => store.hydrate(),
    flush: (): Promise<void> => store.flush(),
    dispose: (): Promise<void> => {
      for (const receipt of receipts.values()) receipt.reject(new Error("Product session closed"));
      receipts.clear();
      return store.dispose();
    },
  });
  // Clients created after bootstrap also need an explicit load handoff. A
  // missing local record is not permission to issue a blind first write.
  if (rt.didHydrate) {
    void store.hydrate().catch((error: unknown) => {
      if (rt.productSessionAbandoned) return;
      const code = reportSyncStorageFailure("sync_outbox_hydrate_failed", syncState, "hydrate", error);
      const label = syncState.startsWith("mobile-review:") ? "Review settings" : "Local settings";
      notify(`${label} could not be restored. Changes to these settings cannot be saved; reload to retry.${code}`, "warning");
    });
  }
  const mutate = <K extends keyof M & string>(name: K, args: ArgsOf<T, M, K>, receipt?: DeferredReceipt): void => {
      if (rt.productSessionAbandoned) {
        receipt?.reject(new Error("Product session closed"));
        return;
      }
      // The sidebar paints from the local replica, so a rename or a reorder can
      // be authored before this state's outbox read completes. Adopt the exact
      // delta baseline first — the same barrier the send path runs before its
      // own durable write — instead of reporting an unsaved change for a race.
      const id = newCmid();
      if (receipt) receipts.set(id, receipt);
      previews.set(id, (value) =>
        (mutators[name] as (value: T, args: unknown) => T)(value, args)
      );
      onChange();
      emitInteractive();
      void store.hydrate().then(() => store.mutateDurably(name, args, id)).catch((error: unknown) => {
        receipts.delete(id);
        if (rt.productSessionAbandoned) {
          receipt?.reject(error);
          return;
        }
        const code = reportSyncStorageFailure("sync_durable_write_failed", syncState, name, error);
        const message = `Local change could not be durably saved; it was not sent. Check browser storage before retrying.${code}`;
        if (receipt) receipt.reject(new Error(message));
        else notify(message, "warning");
      }).finally(() => {
        previews.delete(id);
        if (!rt.productSessionAbandoned) {
          onChange();
          emitInteractive();
        }
      });
  };
  return {
    ready: () => ready,
    pending: () => previews.size + store.pending().length,
    base: (): T => store.baseValue(),
    view: (): T => {
      let value = store.get();
      for (const project of previews.values()) value = project(value);
      return value;
    },
    mutate: (name, args) => mutate(name, args),
    mutateAcknowledged: (name, args) => {
      const receipt = deferredReceipt();
      mutate(name, args, receipt);
      return receipt.promise;
    },
  };
}

export const titleSync = registerSync<TitleMap, typeof titleMutators>("title", { kind: "service", state: "title" }, titleMutators, {});

export const orderSync = registerSync<OrderList, typeof orderMutators>("order", { kind: "service", state: "order" }, orderMutators, []);

export const workspaceOrderSync = registerSync<OrderList, typeof orderMutators>("workspace-order", { kind: "service", state: "workspace-order" }, orderMutators, []);

export const foldersSync = registerSync<SessionFoldersValue, typeof sessionFolderMutators>(
  "folders",
  { kind: "service", state: "folders" },
  sessionFolderMutators,
  EMPTY_SESSION_FOLDERS,
);
