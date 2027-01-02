import { newServiceOnly } from "../auth/probeLater";
import { forgetBtw, receiveBtw, reconcileBtw } from "../btw/btwStore";
import { isContextClear } from "../contextBoundaries";
import { networkDiagnostic } from "../networkUiTelemetry";
import { deliveryDiagnostic, deliveryEcho, mutationRejected } from "../deliveryUiTelemetry";
import { projectConfigOptions } from "../configOptionProjection";
import { notifyLineageChanged } from "../ancestorHistory";
import { forgetSessionAuthority } from "../backgroundTasks";
import { receiveCallApproval } from "../callApproval";
import { lastContextClearSeq, snapshotJoinGap } from "../canonicalTimeline";
import { announceDraftChanges } from "../documents/store";
import { discardDraft, pruneDrafts } from "../draftStore";
import { resetExploreAfterContextClear } from "../explore/exploreStore";
import { notifyHaptic } from "../haptic";
import { acceptsMachineSnapshot, projectMachineOccupancy } from "../machineState";
import { reportClientLog, reportClientMetric } from "../observability";
import { discardPendingEdits, prunePendingEdits } from "../pendingEditStore";
import { announceProductAuthSession } from "../productAuthEvents";
import { productSyncPrincipal } from "../productSyncIdentity";
import { observePromptSuggestion } from "../promptSuggestions";
import { type Envelope, type Outbound, type SessionMeta } from "../protocol";
import { knownRowsChanged } from "../lastKnownRows";
import { knownRows } from "./knownRows";
import { reconcileProviderCatalog } from "../providerCatalogRegistry";
import { clearSessionRemoved } from "../removedSessionFence";
import { decodeSidebarUnavailable } from "../sidebarUnavailable";
import { envelopeCompletesPromptEcho, promptEchoReadyToReplaceOptimistic } from "../sendImagePreviews";
import { evictSessionContext, pendingContextSend } from "../sessionContext";
import { admitSuccessor } from "../successorHandoff";
import { classifyReplicaSnapshot, dropStaleReplicaPrefix, removeSessionById, upsertSession } from "../sessionDelta";
import { errorNoticeFrom } from "../sessionErrorNotice";
import { applyEnvelope, containsSeq, mergeEvents, mergeSnapshot } from "../storeTimeline";
import { endsStream, takeUncertain } from "../streamFold";
import { listedOrJustCreatedSessions } from "../transcriptSessionCache";
import { recordTurnEndSeq } from "../turnEndWatermark";
import { fireAlert, vibrateAlertOn } from "../turnNotify";
import { type UsageSnapshot } from "../usageLimits";
import { isTurnActivityUpdate } from "../turnWaiting.ts";
import { observeCommandTime } from "../openCommand";
import { type ErrorNotice, INACTIVE_HISTORY_HIGH_WATER, INACTIVE_HISTORY_TAIL, type QueuedMessage } from "./types";
import { acknowledgeActionProbe, clearBoundaries, completeQuestionPages, configOptionsRevisions, dropTranscriptSession, echoedOptimisticCmids, ensurePeeked, markSessionTurnActivity, peekedSessions, qClients, qFailure, qStatus, replica, replicaTails, retainTranscriptSessions, rt, SEEDED_LINEAGE_TTL_MS, seededCreatedLineage, sessionHydrationRetryTimers, sessionHydrations, setState, suppressedInFlight, syncClients, telemetryOperations, touchTranscriptSession, transcriptEpoch, transcriptIsCached, unlistedCreatedSessions } from "./state";
import { discardReplicaTimeline, dropReplicaSession, markTranscriptLive, persistHeld, prefetch, publishSyncStatus, retainReplicaSessions, schedulePrefetch, schedulePrefetchAfterActive, scheduleReplicaTail, withoutReplicaSyncedAt } from "./replica";
import { commitSessions, mobileReviewClient } from "./workspace";
import { dropClearedPrefix, fillSnapshotJoinGap, hydrateSession, releaseHistoryTail } from "./history";
import { commitQueue, forgetDeliveryFailure, observeRecoveredSend, rescueOrphanedDelivery, retireEchoedRecoveryDrafts, settleStaleRowMutation } from "./queueCore";
import { applyQueuePatch, clearOptTimers, isQueuedSend, reconcileOptimistic, reconcileReadyOptimistic, restoreRefusedQueuedSend } from "./queueRecovery";

function syncSessionDelta(next: SessionMeta[], removed: boolean): void {
  rt.rawSessions = next;
  if (!removed && (!rt.state.sessionsLoaded || rt.state.sessionsSource !== "live")) {
    setState({ ...withoutReplicaSyncedAt(rt.state), sessionsLoaded: true, sessionsSource: "live" });
  }
  commitSessions();
  rt.ops.reportRetainedClosures(rt.rawSessions);
  replica.recordSessions(rt.rawSessions, knownRows);
  const machines = projectMachineOccupancy(rt.state.machines, rt.rawSessions);
  if (machines !== rt.state.machines) setState({ ...rt.state, machines });
}

function applySessionUpdated(session: SessionMeta): void {
  clearSessionRemoved(session.id);
  let normalized = session;
  const seeded = seededCreatedLineage.get(session.id);
  if (seeded !== undefined) {
    const expired = Date.now() - seeded.seededAt > SEEDED_LINEAGE_TTL_MS;
    const trashed = session.trashed_at_ms !== undefined && session.trashed_at_ms !== null;
    const confirmed =
      (seeded.continued_from === undefined || session.continued_from === seeded.continued_from) &&
      (seeded.forked_from === undefined || session.forked_from === seeded.forked_from);
    if (expired || trashed || confirmed) {
      seededCreatedLineage.delete(session.id);
    } else if (session.continued_from === undefined && session.forked_from === undefined) {
      normalized = {
        ...session,
        ...(seeded.continued_from !== undefined ? { continued_from: seeded.continued_from } : {}),
        ...(seeded.forked_from !== undefined ? { forked_from: seeded.forked_from } : {}),
      };
    }
  }
  const { sessions, previous } = upsertSession(rt.rawSessions, normalized);
  if (previous === undefined && normalized.continued_from !== undefined && normalized.continued_from === rt.openedSessionId) {
    // The source's Trash broadcast can move the reader here before the send
    // receipt does, so the successor is prepared on its first broadcast.
    admitSuccessor(normalized, { message: pendingContextSend(normalized.continued_from) });
  }
  unlistedCreatedSessions.delete(session.id);
  syncSessionDelta(sessions, false);
  if (previous === undefined || previous.status !== normalized.status) schedulePrefetch();
  if (
    rt.openedSessionId === session.id && !rt.state.hydrated.has(rt.openedSessionId) &&
    !sessionHydrations.has(rt.openedSessionId) && !sessionHydrationRetryTimers.has(rt.openedSessionId) &&
    rt.state.connected && globalThis.document?.visibilityState !== "hidden"
  ) {
    touchTranscriptSession(rt.openedSessionId);
    void hydrateSession(rt.openedSessionId);
  }
  if (rt.state.connected && peekedSessions.has(session.id)) ensurePeeked(session.id);
}

function applySessionRemoved(sessionId: string): void {
  unlistedCreatedSessions.delete(sessionId);
  seededCreatedLineage.delete(sessionId);
  clearBoundaries.delete(sessionId);
  prefetch.drop(sessionId);
  syncSessionDelta(removeSessionById(rt.rawSessions, sessionId).sessions, true);
  // Targeted deletion only: an individual removal never prunes unrelated
  // drafts or caches in shared storage (whole-list pruning stays on `sessions`).
  discardDraft(sessionId);
  discardPendingEdits(sessionId);
  dropTranscriptSession(sessionId);
  dropReplicaSession(sessionId);
  evictSessionContext(sessionId);
  schedulePrefetch();
}

/** `through` is the last sequence this read surely contains. It is null when
 * the read belongs to an earlier connection. */
function applySnapshot(msg: Extract<Outbound, { type: "snapshot" }>, through: number | null = 0): void {
  // A hydration response can race an LRU eviction. Reopening the session
  // starts a fresh bootstrap; retaining this stale response would defeat the
  // cache bound and can overwrite a newer transcript epoch.
  // The OPENED session's snapshot is never a cache miss to discard: that is
  // the one transcript the user is looking at, so it takes an MRU slot
  // instead of leaving the skeleton up with no further snapshot coming.
  if (!transcriptIsCached(msg.session_id)) {
    if (msg.session_id !== rt.openedSessionId) return;
    touchTranscriptSession(msg.session_id);
  }
  const cachedReplicaTail = replicaTails.get(msg.session_id);
  const currentTimeline = rt.state.timelines.get(msg.session_id) ?? [];
  const source = rt.state.transcriptSources.get(msg.session_id)?.source;
  const reconciliation = classifyReplicaSnapshot(
    source,
    cachedReplicaTail ?? currentTimeline,
    msg.events,
  );
  let existingTimeline: Envelope[] = currentTimeline;
  let baseTimelines = rt.state.timelines;
  let reseedPagination = false;
  if (reconciliation === "conflict") {
    discardReplicaTimeline(msg.session_id);
    existingTimeline = [];
    baseTimelines = rt.state.timelines;
  } else if (reconciliation === "stale_prefix") {
    existingTimeline = dropStaleReplicaPrefix(
      currentTimeline,
      cachedReplicaTail ?? currentTimeline,
    );
    baseTimelines = new Map(rt.state.timelines).set(msg.session_id, existingTimeline);
    reseedPagination = true;
  } else if (reconciliation === "reseed_empty") {
    reseedPagination = true;
  }
  if (reseedPagination) {
    // Supersede any in-flight history page request started against the old
    // replica cursor so it cannot overwrite the reseeded pagination cursor.
    transcriptEpoch.set(msg.session_id, (transcriptEpoch.get(msg.session_id) ?? 0) + 1);
    completeQuestionPages.delete(msg.session_id);
  }
  replicaTails.delete(msg.session_id);
  // Clear is destructive: every row before the newest boundary in either the
  // fresh tail or the live timeline was deleted durably. Drop pre-clear rows
  // so an older snapshot can neither resurrect cleared history nor page for it.
  const clearedBefore = [
    lastContextClearSeq(msg.events),
    reconciliation === "conflict" ? null : lastContextClearSeq(existingTimeline),
    clearBoundaries.get(msg.session_id) ?? null,
  ].reduce<number | null>((max, seq) => (seq === null ? max : max === null ? seq : Math.max(max, seq)), null);
  if (clearedBefore !== null) clearBoundaries.set(msg.session_id, clearedBefore);
  if (clearedBefore !== null && existingTimeline.some((event) => event.seq < clearedBefore)) {
    dropClearedPrefix(msg.session_id, clearedBefore);
    existingTimeline = existingTimeline.filter((event) => event.seq >= clearedBefore);
    baseTimelines = new Map(rt.state.timelines).set(msg.session_id, existingTimeline);
  }
  const incomingEvents = clearedBefore !== null
    ? msg.events.filter((event) => event.seq >= clearedBefore)
    : msg.events;
  const joinGap = reconciliation === "stale_prefix"
    ? null
    : snapshotJoinGap(existingTimeline, incomingEvents);
  const timelines = through === null
    ? mergeEvents(baseTimelines, msg.session_id, incomingEvents)
    : mergeSnapshot(baseTimelines, msg.session_id, incomingEvents, through);
  const finalTimeline = timelines.get(msg.session_id) ?? [];
  const hydrated = rt.state.hydrated.has(msg.session_id)
    ? rt.state.hydrated
    : new Set(rt.state.hydrated).add(msg.session_id);
  const pagination = !reseedPagination && rt.state.pagination.has(msg.session_id)
    ? rt.state.pagination
    : new Map(rt.state.pagination).set(msg.session_id, {
        reachedStart: msg.reached_start,
        loadingOlder: false,
        beforeSeq: incomingEvents[0]?.seq ?? null,
      });
  const confirmedCmids = new Set(
    incomingEvents.flatMap((event) => {
      if (event.cmid === undefined) return [];
      const local = rt.state.optimisticMessages.get(msg.session_id)?.find((row) => row.cmid === event.cmid);
      return local !== undefined && !promptEchoReadyToReplaceOptimistic(local, finalTimeline)
        ? [] : [event.cmid];
    }),
  );
  const optimisticMessages = confirmedCmids.size === 0
    ? rt.state.optimisticMessages
    : reconcileReadyOptimistic(
      rt.state.optimisticMessages,
      msg.session_id,
      finalTimeline,
    );
  setState({
    ...rt.state,
    timelines,
    hydrated,
    pagination,
    optimisticMessages,
    transcriptSources: markTranscriptLive(rt.state.transcriptSources, msg.session_id),
  });
  scheduleReplicaTail(msg.session_id, true);
  if (joinGap) {
    void fillSnapshotJoinGap(
      msg.session_id,
      joinGap.beforeSeq,
      joinGap.untilSeq,
    );
  }
  if (confirmedCmids.size > 0) {
    const client = qClients.get(msg.session_id);
    const confirmedMutations = (client?.pending() ?? []).filter((mutation) => {
      const args = mutation.args as { row?: QueuedMessage };
      const cmid = args.row?.cmid;
      return confirmedCmids.has(mutation.id) || (cmid !== undefined && confirmedCmids.has(cmid));
    });
    if (client !== undefined && confirmedMutations.length > 0) {
      for (const mutation of confirmedMutations) {
        const args = mutation.args as { row?: QueuedMessage };
        const cmid = args.row?.cmid ?? mutation.id;
        deliveryEcho(msg.session_id, cmid, "snapshot");
        suppressedInFlight.add(cmid);
        clearOptTimers(mutation.id);
        qStatus.delete(mutation.id);
        qStatus.delete(cmid);
        forgetDeliveryFailure(mutation.id, cmid);
      }
      client.confirm(confirmedMutations.map((mutation) => mutation.id));
      commitQueue(msg.session_id);
      for (const mutation of confirmedMutations) {
        const args = mutation.args as { row?: QueuedMessage };
        const cmid = args.row?.cmid ?? mutation.id;
        suppressedInFlight.delete(cmid);
      }
    }
  }
  retireEchoedRecoveryDrafts(msg.session_id, incomingEvents);
  const retry = sessionHydrationRetryTimers.get(msg.session_id);
  if (retry !== undefined) clearTimeout(retry);
  sessionHydrationRetryTimers.delete(msg.session_id);
}

function applyCommandResult(
  msg: Extract<Outbound, { type: "command_result" }>,
): void {
  // Service-scoped title/folder renames and sidebar orders share the existing
  // addressed refusal envelope. A peer's refusal must never affect our own outbox.
  if (msg.session_id === "") {
    for (const client of syncClients.values()) if (client.reject(msg.cmid, msg.message)) break;
    return;
  }
  // A refusal only changes the outbox that owns its operation ID.
  const client = qClients.get(msg.session_id);
  const pending = client?.pending().find((mutation) => {
    const args = mutation.args as { row?: QueuedMessage };
    return mutation.id === msg.cmid || args.row?.cmid === msg.cmid;
  });
  if (client === undefined || pending === undefined) return;
  clearOptTimers(pending.id);
  mutationRejected(msg.session_id, pending.name, pending.id, (pending.args as { id?: string }).id, msg.outcome);
  if (msg.outcome === "stale") {
    // The session is fine; only the targeted row is gone. Keep an edit's
    // text, retire the mutation, and say what happened once. That recovery
    // write can itself stall: hold the rejected mutation before awaiting it.
    qStatus.set(pending.id, "failed");
    qFailure.set(pending.id, msg.message);
    commitQueue(msg.session_id);
    persistHeld(msg.session_id);
    void settleStaleRowMutation(msg.session_id, pending);
    return;
  }
  deliveryDiagnostic("delivery", msg.session_id, "anomaly.send_error", { cmid: msg.cmid, outcome: msg.outcome }, "anomaly");
  const reason = msg.outcome === "not_found" ? "This session no longer exists" : msg.message;
  qStatus.set(pending.id, "failed");
  qFailure.set(pending.id, reason);
  commitQueue(msg.session_id);
  persistHeld(msg.session_id);
  if (msg.outcome === "not_found") void rescueOrphanedDelivery(msg.session_id, pending);
  else if (msg.outcome === "rejected" && (isQueuedSend(pending.name) || (pending.name === "activateDraft" && (pending.args as { wrapUp?: boolean }).wrapUp === true))) void restoreRefusedQueuedSend(msg.session_id, pending.id, reason);
}

// Include expired just-created IDs and replacements with unchanged list length.
let lastDraftSessions: ReadonlySet<string> | undefined;
function scanDraftKeys(valid: ReadonlySet<string>): boolean {
  const previous = lastDraftSessions;
  lastDraftSessions = valid;
  if (!previous) return true;
  for (const id of previous) if (!valid.has(id)) return true;
  return false;
}

function handleSessionsMessage(msg: Extract<Outbound, { type: "sessions" }>): void {

      // No alert here: a status flip (busy → running) fired on mid-turn churn and
      // missed permission pauses. The chime/vibration is now driven precisely by
      // the `turn_end` + `permission_request` events in `case "event"` below.
      // Commit the list — the queue drain is now server-side, so there's no
      // client-side in-flight reconciliation to do. `sessionsLoaded` latches true
      // on the first list so the UI can detect a now-gone persisted focus.
      // Keep the raw list; the rendered `sessions` is re-derived with the title +
      // order overlays so a synced rename/reorder isn't clobbered by an unrelated
      // `sessions` broadcast (status flip, new/deleted session). The overlays are
      // the client's source of truth for title + order.
      const prev = rt.rawSessions;
      seededCreatedLineage.clear();
      rt.rawSessions = msg.sessions;
      if (!rt.state.sessionsLoaded || rt.state.sessionsSource !== "live" || !rt.state.sessionsListed) {
        setState({ ...withoutReplicaSyncedAt(rt.state), sessionsLoaded: true, sessionsSource: "live", sessionsListed: true });
      }
      commitSessions();
      rt.ops.reportRetainedClosures(msg.sessions);
      replica.recordSessions(msg.sessions, knownRows);
      schedulePrefetch();
      const machines = projectMachineOccupancy(rt.state.machines, msg.sessions);
      if (machines !== rt.state.machines) setState({ ...rt.state, machines });
      const validSessions = listedOrJustCreatedSessions(
        new Set(msg.sessions.map((s) => s.id)),
        unlistedCreatedSessions,
        Date.now(),
      );
      for (const s of prev) if (!validSessions.has(s.id)) clearBoundaries.delete(s.id);
      for (const s of msg.sessions) clearSessionRemoved(s.id);
      pruneDrafts(validSessions, scanDraftKeys(validSessions));
      prunePendingEdits(validSessions);
      retainTranscriptSessions(validSessions);
      retainReplicaSessions(validSessions);
      // An opened transcript with neither history nor a fetch in progress has
      // no other way back from its skeleton; the list proves it still exists.
      if (
        rt.openedSessionId !== undefined && validSessions.has(rt.openedSessionId) &&
        !rt.state.hydrated.has(rt.openedSessionId) &&
        !sessionHydrations.has(rt.openedSessionId) &&
        !sessionHydrationRetryTimers.has(rt.openedSessionId) &&
        rt.state.connected && globalThis.document?.visibilityState !== "hidden"
      ) {
        touchTranscriptSession(rt.openedSessionId);
        void hydrateSession(rt.openedSessionId);
      }
      if (rt.state.connected) {
        for (const peeked of peekedSessions.keys()) {
          if (validSessions.has(peeked)) ensurePeeked(peeked);
        }
      }
}

// Plain live streaming can only append or coalesce an irrelevant tail.
// Share a token across these successors, including frame-batched updates.
export const streamingTimelineIdentity = new WeakMap<Envelope[], object>();

function recordStreamingTimeline(previous: Envelope[], next: Envelope[], env: Envelope): void {
  if (previous === next || env.kind !== "update") return;
  const kind = env.update.sessionUpdate;
  if (kind !== "agent_message_chunk" && kind !== "agent_thought_chunk" && kind !== "usage_update") return;
  const identity = streamingTimelineIdentity.get(previous) ?? {};
  streamingTimelineIdentity.set(previous, identity);
  streamingTimelineIdentity.set(next, identity);
}

function handleEventMessage(msg: Extract<Outbound, { type: "event" }>): void {

      const env = msg.envelope;
      const clearFloor = clearBoundaries.get(env.session_id);
      if (clearFloor !== undefined && env.seq < clearFloor) return;
      if (!containsSeq(rt.state.timelines.get(env.session_id) ?? [], env.seq)) {
        observeRecoveredSend(env);
        observePromptSuggestion(env);
        observeCommandTime(env);
      }
      if (env.kind === "update") {
        if (env.update.sessionUpdate === "user_message_chunk") telemetryOperations.userEcho(env.session_id, env.cmid);
        if (env.update.sessionUpdate === "agent_message_chunk") telemetryOperations.firstOutput(env.session_id, env.session_id === rt.openedSessionId);
        if (isTurnActivityUpdate(env.update.sessionUpdate)) {
          markSessionTurnActivity(env.session_id);
        }
      } else if (env.kind === "permission_request") {
        markSessionTurnActivity(env.session_id);
      }
      const clearsContext = env.kind === "update" &&
        isContextClear(env.update.sessionUpdate);
      // Clear deletes every anchored row; their reconciled state goes too.
      if (clearsContext) forgetSessionAuthority(env.session_id);
      // Attention alert — a permission request needs a decision. Snapshot/history
      // replays take another reducer path, so past requests never re-alert.
      if (env.kind === "permission_request") fireAlert("decision");
      // The dispatched prompt's user-echo carries the originating client's cmid
      // → CONFIRMS the optimistic chat bubble. Cross-signal: a submit GUESSED as
      // a chat send but actually QUEUED is confirmed here too — so also drop that
      // cmid from the queue sync client's pending (the wrong-guess self-heal).
      const cmid = env.cmid;
      // Only touch the queue when this cmid is ACTUALLY a queue pending (a
      // wrong-guessed submit that dispatched). Guarding avoids a spurious
      // queues/drafts reference churn on every chat echo — keeps the immutable
      // transcript optimization's referential stability intact.
      const qc = cmid === undefined ? undefined : qClients.get(env.session_id);
      if (cmid !== undefined && qc !== undefined && qc.pending().some((m) => m.id === cmid)) {
        qc.confirm([cmid]);
        deliveryEcho(env.session_id, cmid, "echo");
        if (qStatus.has(cmid)) {
          clearOptTimers(cmid);
          qStatus.delete(cmid);
        }
        forgetDeliveryFailure(cmid);
        commitQueue(env.session_id);
      }
      const pagination = clearsContext
        ? new Map(rt.state.pagination).set(env.session_id, {
            reachedStart: true,
            loadingOlder: false,
            beforeSeq: null,
          })
        : rt.state.pagination;
      let optimisticMessages = rt.state.optimisticMessages;
      if (clearsContext) {
        clearBoundaries.set(
          env.session_id,
          Math.max(clearBoundaries.get(env.session_id) ?? 0, env.seq),
        );
        resetExploreAfterContextClear(env.session_id); notifyLineageChanged(env.session_id);
        completeQuestionPages.delete(env.session_id);
        transcriptEpoch.set(
          env.session_id,
          (transcriptEpoch.get(env.session_id) ?? 0) + 1,
        );
        if (optimisticMessages.has(env.session_id)) {
          optimisticMessages = new Map(optimisticMessages);
          optimisticMessages.delete(env.session_id);
        }
      }
      if (env.kind === "turn_end") recordTurnEndSeq(env.session_id, env.seq);
      const cached = transcriptIsCached(env.session_id);
      const timelines = cached ? applyEnvelope(rt.state.timelines, env) : rt.state.timelines;
      if (
        cached && (
          cmid !== undefined ||
          (env.kind === "update" &&
            env.update.sessionUpdate === "user_message_chunk")
        )
      ) {
        // A tagged non-chunk event is not a painted user row. Drop the overlay
        // only when the presented echo can actually replace it.
        optimisticMessages = reconcileReadyOptimistic(
          optimisticMessages,
          env.session_id,
          timelines.get(env.session_id) ?? [],
        );
      }
      // Persisted history carries a cmid only for prompts echoed since the
      // submission ledger shipped, so the timeline copy of an echo is not a
      // reliable readiness witness. Remember
      // that this device's prompt was echoed; the turn's first agent work
      // proves every block landed. Retire the overlay there, or it keeps hiding
      // the newest human row and repaints this prompt as still sending.
      if (
        cmid !== undefined && env.kind === "update" &&
        env.update.sessionUpdate === "user_message_chunk" &&
        optimisticMessages.get(env.session_id)?.some((message) => message.cmid === cmid)
      ) {
        echoedOptimisticCmids.add(cmid);
      } else if (echoedOptimisticCmids.size > 0 && envelopeCompletesPromptEcho(env)) {
        optimisticMessages = reconcileOptimistic(
          optimisticMessages,
          env.session_id,
          echoedOptimisticCmids,
        );
      }
      const previousTimeline = rt.state.timelines.get(env.session_id);
      const nextTimeline = timelines.get(env.session_id);
      // The message ended, so one more read says where the last snapshot of it stopped.
      if (nextTimeline && rt.state.connected && endsStream(env) && takeUncertain(nextTimeline)) {
        const reread = (): void => void rt.ops.hydrateSession(env.session_id);
        const running = sessionHydrations.get(env.session_id)?.promise;
        if (running === undefined) reread(); else void running.then(reread, reread);
      }
      if (previousTimeline && nextTimeline) recordStreamingTimeline(previousTimeline, nextTimeline, env);
      if (
        timelines !== rt.state.timelines ||
        pagination !== rt.state.pagination ||
        optimisticMessages !== rt.state.optimisticMessages
      ) setState({
        ...rt.state,
        // Live fan-out covers every running session. Only the MRU working set
        // owns transcript payloads; inactive evictions rehydrate on demand.
        timelines,
        pagination,
        optimisticMessages,
      });
      if (
        env.session_id !== rt.openedSessionId &&
        (rt.state.timelines.get(env.session_id)?.length ?? 0) > INACTIVE_HISTORY_HIGH_WATER
      ) {
        releaseHistoryTail(env.session_id, INACTIVE_HISTORY_TAIL);
      }
      // Only the opened transcript checkpoints turn boundaries immediately.
      // A clear without a live timeline is a deletion fence. It must survive
      // eviction even if no subsequent background tail is produced.
      if (clearsContext && (!cached || rt.state.transcriptSources.get(env.session_id)?.source !== "live")) {
        if (cached || rt.cachedTailSessions.has(env.session_id)) {
          replica.session(env.session_id).scheduleTail(
            () => ({ receivedAt: Date.now(), lastSeq: env.seq, reachedStart: true, events: [env] }),
            { immediate: true },
          );
        } else dropReplicaSession(env.session_id);
      } else if (cached) scheduleReplicaTail(env.session_id, env.kind !== "update" || clearsContext);
}

const SWARM_UPDATE_EVENT_GUARD = true;
void SWARM_UPDATE_EVENT_GUARD;

function dispatchWindowEvent(name: string, detail: Record<string, unknown>): void {
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(name, { detail }));
  }
}

function announceTaskUpdate(msg: Extract<Outbound, {
  type: "session_tasks_updated" | "session_task_output_available";
}>): void {
  if (msg.type === "session_tasks_updated") {
    dispatchWindowEvent("cowboy:session-tasks-updated", {
      sessionId: msg.session_id, bootEpoch: msg.controller_boot_epoch, watermark: msg.controller_watermark_seq,
    });
  } else {
    dispatchWindowEvent("cowboy:session-task-output-available", {
      sessionId: msg.session_id, taskId: msg.task_id, totalBytes: msg.total_bytes, outputEvicted: msg.output_evicted,
    });
  }
}

function applyMachineSnapshot(msg: Extract<Outbound, { type: "machines" }>): void {
  if (!acceptsMachineSnapshot(
    rt.state.machinesRevision,
    rt.state.machinesLoaded && rt.machinesSource === "live",
    msg.revision,
    msg.resync === true,
  )) return;
  rt.machinesSource = "live";
  setState({
    ...rt.state,
    machines: projectMachineOccupancy(msg.machines, rt.state.sessions),
    machinesLoaded: true,
    machinesRevision: msg.revision,
  });
  replica.recordMachines(msg.revision, msg.machines);
  // A Provider release installed after this tab read the Catalog would
  // otherwise vanish from exact-identity joins until a reload.
  reconcileProviderCatalog(msg.machines.map((machine) => machine.plugins));
}

type UsageSnapshotWithPassive = UsageSnapshot & { readonly passive?: unknown };

/**
 * Global WS `usage` broadcasts intentionally omit owner-scoped `passive` spend
 * attribution. Preserve previously loaded owner `passive` state when applying a
 * broadcast frame that omits `passive`.
 */
export function mergeUsageSnapshot(
  previous: UsageSnapshot | null,
  incoming: UsageSnapshot,
): UsageSnapshot {
  const nextWithPassive = incoming as UsageSnapshotWithPassive;
  if (nextWithPassive.passive !== undefined) {
    return incoming;
  }
  const prevPassive = (previous as UsageSnapshotWithPassive | null)?.passive;
  if (prevPassive !== undefined) {
    return { ...incoming, passive: prevPassive } as UsageSnapshot;
  }
  return incoming;
}

export function handle(msg: Outbound): void {
  switch (msg.type) {
    case "btw_event":
      receiveBtw(msg);
      break;
    case "connection_probe":
      if (acknowledgeActionProbe(msg.nonce)) {
        const durationMs = performance.now() - rt.foregroundProbeStartedAt;
        networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "probe_ok", duration_ms: durationMs });
        reportClientMetric("websocket_probe_duration_ms", durationMs);
        reportClientLog("info", "websocket_probe_succeeded", "Reused the existing Matrix connection", {
          nonce: msg.nonce,
          duration_ms: durationMs,
        });
      }
      break;
    case "auth_session":
      announceProductAuthSession(msg.session);
      break;
    case "client_capacity":
      setState({ ...rt.state, activeCapacity: msg.capacity });
      break;
    case "bootstrap_complete":
      rt.liveBootstrapped = true;
      schedulePrefetchAfterActive();
      // Usage is pushed only when it changes; read the current value once per
      // connection so a reconnecting client is never stale.
      void rt.ops.loadUsageSnapshot().catch(() => undefined);
      window.dispatchEvent(new CustomEvent("cowboy:account-usage-changed", { detail: productSyncPrincipal() }));
      break;
    case "usage":
      setState({ ...rt.state, usage: mergeUsageSnapshot(rt.state.usage, msg.snapshot) });
      break;
    case "account_usage_changed":
      window.dispatchEvent(new CustomEvent("cowboy:account-usage-changed", { detail: msg.owner_user_id }));
      break;
    case "call_approval":
      receiveCallApproval(msg.session_id, msg.approval);
      break;
    case "ping":
      // Heartbeat: its ARRIVAL is the signal (onmessage stamps liveness.lastMessageAt for
      // the liveness watchdog). An age alone changes the sync status.
      rt.stateAgeMs = msg.age_ms ?? 0;
      publishSyncStatus();
      break;
    case "sessions": {
      reconcileBtw(msg.sessions);
      handleSessionsMessage(msg);
      break;
    }
    case "machines":
      applyMachineSnapshot(msg);
      break;
    case "session_updated":
      applySessionUpdated(msg.session);
      break;
    case "session_removed":
      forgetBtw(msg.session_id);
      applySessionRemoved(msg.session_id);
      break;
    case "snapshot":
      applySnapshot(msg);
      break;
    case "event": {
      handleEventMessage(msg);
      break;
    }
    case "config_options": {
      configOptionsRevisions.set(
        msg.session_id,
        (configOptionsRevisions.get(msg.session_id) ?? 0) + 1,
      );
      const next = new Map(rt.state.configOptions);
      next.set(msg.session_id, projectConfigOptions(msg.options));
      setState({ ...rt.state, configOptions: next });
      scheduleReplicaTail(msg.session_id, false);
      knownRowsChanged();
      break;
    }
    case "sync_patch": {
      // Arbiter snapshot for one state: fold it into that state's sync client
      // (keeps the highest version unless `resync` forces it, drops confirmed
      // pending, rebases the rest). Per-session queue states route to the queue
      // path; title/order to their registered clients. Unknown → ignored.
      const resync = msg.resync === true;
      if (msg.state === "sidebar-unavailable") setState({ ...rt.state, sidebarUnavailable: decodeSidebarUnavailable(msg.value) });
      if (msg.state.startsWith("queue:")) {
        telemetryOperations.acknowledge(msg.state.slice("queue:".length), msg.confirmed);
        applyQueuePatch(msg.state.slice("queue:".length), msg.version, msg.value, msg.confirmed, resync);
        const queueSession = msg.state.slice("queue:".length);
        retireEchoedRecoveryDrafts(queueSession, rt.state.timelines.get(queueSession) ?? []);
      } else if (msg.state === "preferences") {
        window.dispatchEvent(new CustomEvent("cowboy:preferences-changed", { detail: msg.value }));
      } else if (msg.state === "drafts") {
        // Independent documents converge over HTTP; this only announces which
        // ones changed so open editors merge them in without polling.
        announceDraftChanges(msg.value);
      } else {
        if (msg.state.startsWith("mobile-review:")) {
          mobileReviewClient(msg.state.slice("mobile-review:".length));
        }
        syncClients.get(msg.state)?.applyPatch(msg.version, msg.value, msg.confirmed, resync);
      }
      break;
    }
    case "settings": {
      // Compatibility tombstone from controllers spanning the rollout.
      break;
    }
    case "command_result":
      applyCommandResult(msg);
      break;
    case "peer_watches_updated":
      dispatchWindowEvent("cowboy:peer-watches-updated", { sessionId: msg.session_id });
      break;
    case "swarm_updated":
      dispatchWindowEvent("cowboy:swarm-updated", { sessionId: msg.session_id, swarmId: msg.swarm_id });
      break;
    case "session_tasks_updated":
    case "session_task_output_available":
      announceTaskUpdate(msg);
      break;
    case "error": {
      rt.errorSeq += 1;
      // exactOptionalPropertyTypes: only include sessionId if non-undefined.
      const notice: ErrorNotice = errorNoticeFrom(rt.errorSeq, msg);
      console.warn("cowboy error:", msg.message);
      setState({ ...rt.state, lastError: notice });
      // Something went wrong with an agent turn → the error chime (only for
      // session-scoped errors; a bare command rejection isn't a "problem" worth a
      // sound). `fireAlert` still self-gates on the setting + tab visibility.
      if (notice.sessionId !== undefined) {
        fireAlert("error");
        if (vibrateAlertOn()) notifyHaptic("error");
      }
      break;
    }
  }
}

export function applyBootstrapMessage(message: Outbound, bootstrapGen: number, applyConfig: boolean, through: number | null = 0): void {
  // The new adapter probes side questions separately. Its live worker
  // decision can arrive while the opening response is being decoded.
  if (message.type === "session_updated" && newServiceOnly() && rt.state.sessionsSource === "live") {
    const btw = rt.state.sessionsById.get(message.session.id)?.btw;
    if (btw && message.session.btw) message = { ...message, session: { ...message.session, btw } };
  }
  if (message.type === "snapshot") return applySnapshot(message, through);
  if (message.type === "config_options" && !applyConfig) return;
  if (message.type === "sync_patch" && message.state.startsWith("queue:")) {
    const sid = message.state.slice("queue:".length);
    telemetryOperations.acknowledge(sid, message.confirmed);
    applyQueuePatch(sid, message.version, message.value, message.confirmed, message.resync === true, bootstrapGen);
    retireEchoedRecoveryDrafts(sid, rt.state.timelines.get(sid) ?? []);
    return;
  }
  handle(message);
}

const meta = import.meta;
if (import.meta.env?.NODE_ENV === "test" && "require" in meta && typeof meta.require === "function") {
  const { test } = meta.require("bun:test");
  const { assertEquals } = meta.require("../../../tools/test-assert.ts");
  test("[ci-count] unchanged sessions and additions perform zero localStorage.key scans", () => {
    const saved = lastDraftSessions;
    const storage = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
    let keys = 0;
    try {
      lastDraftSessions = undefined;
      Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
        length: 1, key: () => { keys++; return "other"; },
      } });
      const frame = (...ids: string[]) => {
        const valid = new Set(ids);
        pruneDrafts(valid, scanDraftKeys(valid));
      };
      frame("a");
      assertEquals(keys, 1);
      frame("a");
      frame("b", "a");
      assertEquals(keys, 1);
      frame("a", "c");
      assertEquals(keys, 2);
    } finally {
      lastDraftSessions = saved;
      if (storage) Object.defineProperty(globalThis, "localStorage", storage);
      else Reflect.deleteProperty(globalThis, "localStorage");
    }
  });
}
