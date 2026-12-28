import { bindCourse, confirmCourses } from "../courseDraft";
import { clientCause, recordActionFailure } from "../clientFailure";
import { deliveryDiagnostic, deliveryEcho } from "../deliveryUiTelemetry";
import type { CurrentTurnConsumeSource } from "../currentTurnDelivery";
import { type Attachment } from "../attachments";
import { discardDurableDelivery } from "../durableDelivery.ts";
import { type DeliveryOrigin, hasRecoveryDraftForSend, homeForOrigin, recoveredSendId, recoveryDraftCmid, retryDeliveryAttempt } from "../localFirstDelivery.ts";
import { reportClientLog } from "../observability";
import { claimOrphanedPendingEdits, finishOrphanedPendingEdit, onPendingEditEncodesSettled } from "../pendingEditStore";
import { recoverPendingEditsFrom } from "../pendingEditRecovery";
import { revealPendingArrival } from "../pendingPanelState";
import { type DraftSchedule, type Envelope, type WireQueued } from "../protocol";
import { syncRemoteQueueEditing } from "../queueEditingHold";
import { QUEUE_TRANSITION_MUTATORS, deliveryConfirmations, settledTransitionIds } from "../queueMutators.ts";
import { fromWire } from "../queueWire";
import { promptEchoReadyToReplaceOptimistic, promptsEchoedBeforeReceipt, transcriptDeliveryVisible } from "../sendImagePreviews";
import { type WrapUpOutboxFields, wrapUpOutboxPatch } from "../wrapUpDelivery";
import { snapshotPatch } from "@cowboy/state-sync";
import { type QValue, type QueuedMessage, SEND_CHECK_MS, contentOf, newCmid, sameQueuedContent } from "./types";
import { clearOptTimers, currentTurnRequests, draftDispatches, echoedOptimisticCmids, isConnected, liveness, notify, olderFailedByNewCmid, optTimers, qClients, qLiveGeneration, qNativeReceipts, queuePreviews, qSaving, qStatus, rt, setInteractiveState, setState, suppressedInFlight, waitForPresentedState, waitForState } from "./state";
import { persistHeld, prepareAuthoredSend } from "./replica";
import { hydrateSession } from "./history";
import { QueueAdmissionDiscarded, armEchoTimers, commandForQueueMutation, commitQueue, dispatchQueueMutation, durableQueue, forgetDeliveryFailure, mutateQueueDurably, qClient, rememberEmptyQueueVersion, saveRecoveredSendAsDraft, withDelivery } from "./queueCore";

/** Optimistic add to drafts or queue: mutate (id = cmid, so the server echo
 *  drops exactly this row — no ghost) + send the command + arm status timers. */
export async function qAdd(
  target: "drafts" | "queue" | "transcript" | "scheduled",
  sessionId: string,
  text: string,
  attachments: Attachment[],
  opts: WrapUpOutboxFields & {
    mode?: "back" | "front" | "force"; origin?: DeliveryOrigin; schedule?: DraftSchedule;
    cmid?: string; sourceCmid?: string; currentTurn?: boolean; nativeDelivery?: QueuedMessage["nativeDelivery"];
    retainedReason?: string;
    nativeConsumeSource?: CurrentTurnConsumeSource;
    /** Continues a send that was already authored and saved. Runs once this
     * row is durable, to retire the row it replaces. */
    onSaved?: () => Promise<void>;
  } = {},
): Promise<void> {
  const mode = opts.mode ?? "back";
  const origin = opts.origin ?? "composer";
  const cmid = opts.cmid ?? newCmid();
  // Restoring the outbox and resolving older held sends can take seconds on a
  // busy device. They run behind the preview, never before it (see below).
  let preparing = (target === "transcript" || target === "queue") && !opts.onSaved;
  const prepare = preparing
    ? async (): Promise<void> => {
      await prepareAuthoredSend(sessionId, opts.sourceCmid, (deciding) => {
        const preview = queuePreviews.get(sessionId)?.get(cmid);
        if (!preview) return;
        preview.deciding = deciding;
        commitQueue(sessionId);
      });
      preparing = false;
    }
    : undefined;
  const row: QueuedMessage = {
    id: `opt-${cmid}`,
    text,
    attachments,
    cmid,
    origin,
    ...(opts.currentTurn ? { currentTurn: true } : {}),
    ...(opts.nativeDelivery ? { nativeDelivery: opts.nativeDelivery } : {}),
    ...(opts.nativeConsumeSource ? { nativeConsumeSource: opts.nativeConsumeSource } : {}),
    ...(opts.retainedReason && { retainedReason: opts.retainedReason }),
    ...wrapUpOutboxPatch(opts),
    ...(opts.schedule !== undefined ? { schedule: opts.schedule } : {}),
  };
  // Set status BEFORE mutating: the local apply fires `onChange` → commitQueue,
  // which reads this status. `mutateDurably` commits the outbox transaction before
  // its transport callback can send. The source editor may clear only after this
  // barrier resolves.
  qStatus.set(cmid, "committing");
  const mutator = target === "drafts"
    ? "addDraft"
    : target === "scheduled"
    ? "scheduleDraft"
    : target === "transcript"
    ? "submitPrompt"
    : mode === "force"
    ? "forceQueue"
    : mode === "front"
    ? "frontQueue"
    : "addQueue";
  if (target !== "transcript") {
    revealPendingArrival({
      kind: target === "drafts" || target === "scheduled" ? "draft" : "queued",
      id: row.id,
      cmid,
    });
  }
  const persistStartedAt = performance.now();
  reportClientLog("info", "delivery_persist_started", "Saving outgoing message locally", {
    session_id: sessionId,
    mutation_id: cmid,
    target,
    connected: isConnected(),
  });
  try {
    // A newly opened session can be authored before its queue read completes.
    // Adopt this outbox's exact delta baseline before saving; unrelated caches
    // and network readiness remain independent of this durability barrier.
    // Direct transcript submission mints its own outbox ID. Preserve the
    // composer capture ID for diagnostics only, outside the durable arguments.
    const captureId = origin === "composer" ? opts.sourceCmid ?? opts.cmid : undefined;
    bindCourse(sessionId, captureId, cmid);
    await mutateQueueDurably(sessionId, mutator, { row }, cmid, prepare, captureId);
  } catch (error) {
    olderFailedByNewCmid.delete(cmid);
    qStatus.delete(cmid);
    // The sync client rolls back its mutation, but commitQueue deliberately
    // retains transcript overlays until an echo arrives. No echo can arrive
    // for a failed local write: retire only this unsent bubble explicitly.
    setState({
      ...rt.state,
      optimisticMessages: reconcileOptimistic(rt.state.optimisticMessages, sessionId, new Set([cmid])),
    });
    commitQueue(sessionId);
    // A declined earlier-message decision is the user's answer, not a
    // storage failure; the source editor keeps the text either way.
    if (preparing || error instanceof QueueAdmissionDiscarded) throw error;
    recordActionFailure("send", "rollback", clientCause(error));
    reportClientLog("error", "delivery_persist_failed", error, {
      session_id: sessionId,
      mutation_id: cmid,
      target,
      error_name: error instanceof Error ? error.name : "unknown",
    });
    notify("Message could not be saved on this device. Your text has been kept; please retry.");
    throw error;
  }
  await opts.onSaved?.();
  reportClientLog("info", "delivery_persist_completed", "Outgoing message saved locally", {
    session_id: sessionId,
    mutation_id: cmid,
    target,
    duration_ms: performance.now() - persistStartedAt,
  });
  const ackLabel = target === "drafts" || target === "scheduled"
    ? "Save draft"
    : "Send message";
  await waitForState(
    (snapshot) =>
      target === "transcript"
        ? transcriptDeliveryVisible(snapshot, sessionId, cmid, attachments)
        : (target === "drafts" || target === "scheduled"
          ? snapshot.drafts
          : snapshot.queues)
          .get(sessionId)
          ?.some((message) => message.cmid === cmid) === true ||
          (target === "queue" && transcriptDeliveryVisible(snapshot, sessionId, cmid, attachments)) ||
          (opts.currentTurn === true &&
            qClients.get(sessionId)?.pending().every((mutation) => mutation.id !== cmid) === true) ||
          // The deterministic recovery add can be confirmed without creating
          // a new row: the runtime parked it first, or its original was
          // already accepted. The local durable mutation has settled.
          (target === "drafts" && recoveredSendId(cmid) !== null &&
            qClients.get(sessionId)?.pending().every((mutation) => mutation.id !== cmid) === true),
    ackLabel,
  );
  if (target === "transcript") {
    await waitForPresentedState(
      (snapshot) =>
        transcriptDeliveryVisible(snapshot, sessionId, cmid, attachments),
      ackLabel,
    );
  }
}

/** Retry by operation id (held notice) or row cmid (inline actions). During
 * an unfinished local write Retry re-opens that admission's deadline; it
 * never smuggles the mutation around the durability barrier. */
export function retryQueued(sessionId: string, cmid: string): void {
  const c = qClients.get(sessionId);
  const pending = pendingNamed(sessionId, cmid);
  const id = pending?.id ?? previewId(sessionId, cmid);
  if (id === undefined) return; // An authoritative row is not a retry record.
  const row = (pending?.args as { row?: QueuedMessage } | undefined)?.row;
  if (row?.currentTurn && (qNativeReceipts.has(id) || currentTurnRequests.has(id))) return;
  forgetDeliveryFailure(id);
  clearOptTimers(id);
  if (queuePreviews.get(sessionId)?.has(id) || draftDispatches.has(id)) {
    qStatus.set(id, "committing");
    commitQueue(sessionId);
    if (pending !== undefined) persistHeld(sessionId);
    return;
  }
  if (pending === undefined || c === undefined) return;
  if (row?.currentTurn) {
    // Receipt observation only, including after reload; never bump or replay.
    qStatus.set(id, "pending");
    void rt.ops.transmitCurrentTurn(sessionId, id, row);
    return;
  }
  c.bump(id);
  qStatus.set(id, "pending");
  dispatchQueueMutation(sessionId, pending, true);
}

/** Discard a (failed) optimistic queue/draft row locally — it never reached the
 *  daemon, so nothing server-side to remove. Persist the outbox removal before
 *  reporting success so a reload cannot resurrect and resend a discarded row. */
async function discardQueueMutationDurably(sessionId: string, cmid: string): Promise<void> {
  if (!qClients.has(sessionId)) return;
  // Fence late durability continuations even while the discard is waiting
  // for the original local restore/write.
  qStatus.set(cmid, "failed");
  clearOptTimers(cmid);
  commitQueue(sessionId);
  persistHeld(sessionId);
  const store = await durableQueue(sessionId);
  await discardDurableDelivery(store, cmid, () => {
    clearOptTimers(cmid);
    qStatus.set(cmid, "failed");
    commitQueue(sessionId);
    persistHeld(sessionId);
  });
}

export async function discardQueued(sessionId: string, cmid: string): Promise<void> {
  const pending = pendingNamed(sessionId, cmid);
  const id = pending?.id ?? previewId(sessionId, cmid) ?? cmid;
  const previews = queuePreviews.get(sessionId);
  const preview = previews?.get(id);
  if (pending === undefined && preview !== undefined && !preview.admitted) {
    // The row has not entered the durable outbox. Removing the preview also
    // revokes its admission identity, so a late restore cannot resurrect it.
    previews?.delete(id);
    if (!previews?.size) queuePreviews.delete(sessionId);
    if (preview.row?.cmid !== undefined) patchMessage(sessionId, preview.row.cmid, "drop");
  } else if (pending !== undefined) {
    await discardQueueMutationDurably(sessionId, id);
  }
  olderFailedByNewCmid.delete(id);
  clearOptTimers(id);
  qStatus.delete(id);
  forgetDeliveryFailure(id);
  commitQueue(sessionId);
  if (pending !== undefined) persistHeld(sessionId);
}

function pendingNamed(
  sessionId: string,
  cmid: string,
): { id: string; name: string; args: unknown } | undefined {
  const pending = qClients.get(sessionId)?.pending() ?? [];
  return pending.find((mutation) => mutation.id === cmid) ??
    pending.findLast((mutation) => (mutation.args as { row?: QueuedMessage }).row?.cmid === cmid);
}

function previewId(sessionId: string, cmid: string): string | undefined {
  const previews = queuePreviews.get(sessionId);
  if (previews?.get(cmid)?.admitted === false) return cmid;
  return [...(previews ?? [])].findLast(([, preview]) => !preview.admitted && preview.row?.cmid === cmid)?.[0];
}

export function isQueuedSend(name: string): boolean { return name === "sendQueued" || name === "forceQueued"; }

export async function restoreRefusedQueuedSend(sessionId: string, id: string, reason: string): Promise<void> {
  recordActionFailure("queue", "ack", "refused");
  await returnFailedQueued(sessionId, id).catch((error) => recordActionFailure("queue", "rollback", clientCause(error)));
  notify(reason);
}

/** Park a failed local send back in the list it left. */
export async function returnFailedQueued(sessionId: string, cmid: string): Promise<void> {
  const pending = pendingNamed(sessionId, cmid);
  if ((pending?.args as { row?: QueuedMessage } | undefined)?.row?.currentTurn && pending) {
    const saved = await saveRecoveredSendAsDraft(sessionId, pending.id, true);
    if (!saved && qClients.get(sessionId)?.pending().some((mutation) => mutation.id === pending.id))
      throw new Error("The retained message has not been saved to Drafts.");
    return;
  }
  if (pending !== undefined && QUEUE_TRANSITION_MUTATORS.has(pending.name)) {
    await discardQueueMutationDurably(sessionId, pending.id);
    clearOptTimers(pending.id);
    qStatus.delete(pending.id);
    const echoCmid = (pending.args as { row?: QueuedMessage }).row?.cmid;
    forgetDeliveryFailure(pending.id);
    if (echoCmid !== undefined) {
      suppressedInFlight.add(echoCmid);
      patchMessage(sessionId, echoCmid, "drop");
    }
    commitQueue(sessionId);
    persistHeld(sessionId);
    return;
  }
  const view = qClients.get(sessionId)?.get();
  const inDrafts = view?.drafts.some((row) => row.cmid === cmid) === true;
  const row = (inDrafts ? view?.drafts : view?.queue)?.find((item) => item.cmid === cmid);
  if (row === undefined) return;
  const home = homeForOrigin(row.origin ?? "composer");
  // Persist the replacement first. If IndexedDB rejects the write, retain the
  // original failed row as the recovery source instead of clearing it first.
  if (home === "draft" && !inDrafts) {
    if (pending !== undefined && ["addQueue", "frontQueue", "forceQueue"].includes(pending.name)
      && qStatus.get(pending.id) === "failed" && !row.currentTurn) {
      await saveRecoveredSendAsDraft(sessionId, pending.id);
      return;
    }
    await qAdd("drafts", sessionId, row.text, row.attachments, { origin: "composer" });
  } else if (home === "queue" && inDrafts) {
    await qAdd("queue", sessionId, row.text, row.attachments, { origin: "queue" });
  }
  await discardQueued(sessionId, cmid);
}

export async function returnFailedMessage(sessionId: string, cmid: string): Promise<void> {
  const row = rt.state.optimisticMessages.get(sessionId)?.find((message) => message.cmid === cmid);
  if (row === undefined) return;
  const pending = pendingNamed(sessionId, cmid);
  if (pending !== undefined && QUEUE_TRANSITION_MUTATORS.has(pending.name)) {
    await returnFailedQueued(sessionId, pending.id);
    return;
  }
  const home = homeForOrigin(row.origin ?? "composer");
  if (home === "draft" && !row.currentTurn) {
    if (pending !== undefined && qStatus.get(pending.id) === "failed") {
      // Use the same single-flight durable save as the automatic deadline.
      await saveRecoveredSendAsDraft(sessionId, pending.id);
      return;
    }
    const sendId = pending?.id ?? cmid;
    if (!hasRecoveryDraftForSend(qClients.get(sessionId)?.baseValue().drafts ?? [], sendId, row)) {
      await qAdd("drafts", sessionId, row.text, row.attachments, {
        origin: row.origin ?? "composer",
        cmid: recoveryDraftCmid(sendId),
      });
    }
  } else {
    await qAdd(home === "queue" ? "queue" : "drafts", sessionId, row.text, row.attachments, {
      origin: row.origin ?? "composer",
    });
  }
  await discardMessage(sessionId, cmid);
}

/** An anonymous recovery draft can outlive the one-shot original receipt.
 * Content matching is only a presentation fallback for already-settled
 * mutations here, never an acknowledgement of a still-unconfirmed send.
 * saveRecoveredSendAsDraft handles the latter at its failure deadline. */
function parkedOutgoingCmids(
  value: QValue,
  rows: readonly QueuedMessage[],
  pending: readonly { id: string; args: unknown }[],
  previousDraftIds: ReadonlySet<string>,
): Set<string> {
  const queued = new Set(value.queue.map((row) => row.cmid));
  const unresolved = new Set(pending.flatMap((mutation) => [
    mutation.id, (mutation.args as { row?: QueuedMessage }).row?.cmid,
  ]));
  // A previously visible anonymous draft may be a different, deliberately
  // identical prompt. Only newly observed anonymous rows can explain a
  // departure; a deterministic recovery cmid is exact at any age.
  const candidates = value.drafts.filter((draft) =>
    draft.cmid !== undefined || !previousDraftIds.has(draft.id)
  );
  return new Set(rows.flatMap((row) =>
    row.cmid !== undefined && !queued.has(row.cmid) && !unresolved.has(row.cmid) &&
    hasRecoveryDraftForSend(candidates, row.cmid, row) ? [row.cmid] : []
  ));
}

function hasOrphanedLocalEdit(sessionId: string): boolean {
  const orphaned = claimOrphanedPendingEdits(sessionId, new Set(), new Set());
  for (const record of orphaned) finishOrphanedPendingEdit(record, false);
  return orphaned.length > 0;
}

// A saved edit may finish loading/encoding after its empty server baseline
// arrived. Give that actual local recovery work a client, not every empty row.
onPendingEditEncodesSettled((sessionId) => {
  if (rt.productSessionAbandoned || qClients.has(sessionId) ||
    qLiveGeneration.get(sessionId) !== rt.socketGeneration || !hasOrphanedLocalEdit(sessionId)) return;
  qClient(sessionId);
  recoverPendingEditsFrom(sessionId, { queue: [], drafts: [] });
});

/** An older Controller does not send the field: it never says that it saves. */
function noteSaving(sessionId: string, saving: boolean | undefined): void {
  if (saving) qSaving.add(sessionId);
  else qSaving.delete(sessionId);
}

/** Fold a queue `sync_patch` for one session: apply (force on resync), clear the
 *  status/timers of any cmid the server confirmed, and cross-signal the chat
 *  overlay (a queue cmid landing also drops a wrong-guessed optimistic bubble). */
export function applyQueuePatch(sessionId: string, version: number, value: unknown, confirmed: string[], resync: boolean, generation?: number): void {
  if (generation !== undefined && generation !== rt.socketGeneration) return;
  const wire = value as {
    queue?: WireQueued[];
    drafts?: WireQueued[];
    editing?: string | null;
    editing_token?: string | null;
    saving?: boolean;
  };
  if (!qClients.has(sessionId) && !wire.queue?.length && !wire.drafts?.length &&
    !wire.editing && !confirmed.length && !queuePreviews.get(sessionId)?.size &&
    !rt.state.optimisticMessages.get(sessionId)?.length && !rt.obligationsBySession.has(sessionId) && !hasOrphanedLocalEdit(sessionId)) {
    rememberEmptyQueueVersion(sessionId, version);
    noteSaving(sessionId, wire.saving);
    qLiveGeneration.set(sessionId, rt.socketGeneration);
    if (wire.editing !== undefined) syncRemoteQueueEditing(sessionId, wire.editing, wire.editing_token);
    recoverPendingEditsFrom(sessionId, { queue: [], drafts: [] });
    commitQueue(sessionId);
    return;
  }
  const store = qClient(sessionId);
  const staleResync = resync && qLiveGeneration.get(sessionId) === rt.socketGeneration && version < store.version();
  if (staleResync) deliveryDiagnostic("queue", sessionId, "anomaly.resync_stale", { revision: version }, "anomaly");
  const forceValue = resync && !staleResync;
  // Stale patches may still acknowledge a cmid, but their old list cannot
  // retire a transition, recover an orphan, or replace the source-id lookup.
  const acceptsValue = forceValue || version > store.version();
  const next: QValue = acceptsValue ? {
    queue: fromWire(wire.queue ?? []),
    drafts: fromWire(wire.drafts ?? []),
    inFlight: [],
    ...(wire.editing !== undefined ? { editing: wire.editing } : {}),
  } : store.baseValue();
  if (acceptsValue) {
    // The row's exact creation identity is also a receipt, even if its
    // one-shot confirmation was lost. Never infer it from matching text.
    confirmed = [...new Set([...confirmed, ...[...next.queue, ...next.drafts].flatMap((row) => row.cmid === undefined ? [] : [row.cmid])])];
  }
  confirmCourses(sessionId, confirmed);
  if (acceptsValue) noteSaving(sessionId, wire.saving);
  if (acceptsValue) deliveryDiagnostic("queue", sessionId, "sync_patch", { queue_len: next.queue.length, draft_count: next.drafts.length, revision: version }, "breadcrumb");
  const previousDraftIds = new Set(store.baseValue().drafts.map((draft) => draft.id));
  // A prompt guessed as queued may dispatch before the creation receipt. Keep
  // its local content available to bridge the empty queue receipt to the echo.
  const acceptedQueueRows = store.pending().flatMap((mutation) => {
    if (!confirmed.includes(mutation.id) ||
      !["addQueue", "frontQueue", "forceQueue"].includes(mutation.name)) return [];
    const row = (mutation.args as { row?: QueuedMessage }).row;
    return row === undefined ? [] : [row];
  });
  const settled = acceptsValue
    ? settledTransitionIds(store.pending(), next, sameQueuedContent)
    : [];
  const retired = new Set([...confirmed, ...settled]);
  const settledSuppressed: string[] = [];
  const baseAfterPatch = acceptsValue ? next : store.baseValue();
  let retiredHeld = false;
  for (const mutation of store.pending()) {
    if (!retired.has(mutation.id)) continue;
    if (QUEUE_TRANSITION_MUTATORS.has(mutation.name)) {
      const echoCmid = (mutation.args as { row?: QueuedMessage }).row?.cmid ?? mutation.id;
      if (baseAfterPatch.queue.some((row) => row.cmid === echoCmid) ||
        baseAfterPatch.drafts.some((row) => row.cmid === echoCmid)) {
        suppressedInFlight.add(echoCmid);
        settledSuppressed.push(echoCmid);
      }
    }
    retiredHeld ||= qStatus.get(mutation.id) === "failed";
    clearOptTimers(mutation.id);
    qStatus.delete(mutation.id);
    forgetDeliveryFailure(mutation.id);
    deliveryEcho(sessionId, mutation.id, "patch");
  }
  // Fold the value and its inferred settlements together. A transition
  // handed off to an agent can leave an echo overlay, but not a mutation.
  store.applyPatch(snapshotPatch(version, next, [...retired]), { force: forceValue });
  if (retiredHeld) persistHeld(sessionId);
  if (acceptsValue) {
    qLiveGeneration.set(sessionId, rt.socketGeneration);
    if (wire.editing !== undefined) syncRemoteQueueEditing(sessionId, wire.editing, wire.editing_token);
    recoverPendingEditsFrom(sessionId, next);
  }
  const delivered = deliveryConfirmations(confirmed, store.pending());
  for (const cmid of delivered) {
    if (qStatus.has(cmid)) {
      clearOptTimers(cmid);
      qStatus.delete(cmid);
    }
    forgetDeliveryFailure(cmid);
    suppressedInFlight.delete(cmid);
  }
  for (const cmid of settledSuppressed) suppressedInFlight.delete(cmid);
  // A local draft can be sent or edited before its add_draft acknowledgement.
  // Once the server assigns an id, deliver the pending mutation using it.
  for (const mutation of store.pending()) {
    if (
      (mutation.name === "activateDraft" || mutation.name === "editDraft") &&
      qStatus.get(mutation.id) === "pending" &&
      !queuePreviews.get(sessionId)?.has(mutation.id) &&
      commandForQueueMutation(sessionId, mutation) !== null
    ) dispatchQueueMutation(sessionId, mutation);
  }
  // A receipt for a prompt this value does not hold proves its echo already
  // exists, possibly before the loaded window; retire it instead of waiting.
  const base = store.baseValue();
  const outgoing = [...(rt.state.optimisticMessages.get(sessionId) ?? []), ...acceptedQueueRows];
  const timeline = rt.state.timelines.get(sessionId) ?? [];
  const echoed = acceptsValue
    ? promptsEchoedBeforeReceipt(confirmed, next, outgoing, timeline)
    : promptsEchoedBeforeReceipt(confirmed, base, outgoing, timeline);
  const parked = parkedOutgoingCmids(base, outgoing, store.pending(), previousDraftIds);
  if (acceptsValue && acceptedQueueRows.length > 0) {
    const optimisticMessages = new Map(rt.state.optimisticMessages);
    const bubbles = [...(optimisticMessages.get(sessionId) ?? [])];
    for (const row of acceptedQueueRows) {
      if (base.queue.some((item) => item.cmid === row.cmid) ||
        base.drafts.some((item) => item.cmid === row.cmid) ||
        bubbles.some((item) => item.cmid === row.cmid) ||
        (row.cmid !== undefined && (echoed.has(row.cmid) || parked.has(row.cmid)))) continue;
      bubbles.push(withDelivery(row, "sending"));
    }
    if (bubbles.length) optimisticMessages.set(sessionId, bubbles);
    setInteractiveState({ ...rt.state, optimisticMessages });
  }
  if (delivered.length > 0 || parked.size > 0 || settledSuppressed.length > 0) {
    // Even an older patch can confirm delivery. Use the latest accepted base
    // to locate its row; an old list must neither erase nor strand the bubble.
    const set = new Set<string | undefined>([
      ...parked,
      ...settledSuppressed,
      ...delivered.filter((cmid) =>
        base.queue.some((row) => row.cmid === cmid) ||
        base.drafts.some((row) => row.cmid === cmid) || echoed.has(cmid)
      ),
    ]);
    for (const cmid of parked) {
      qStatus.delete(cmid);
      forgetDeliveryFailure(cmid);
    }
    setState({ ...rt.state, optimisticMessages: reconcileOptimistic(rt.state.optimisticMessages, sessionId, set) });
  }
  // A handoff may retire the mutation before its echo. Adopt a deadline for
  // retained bubbles; repeated receipts cannot extend an existing deadline.
  for (const row of rt.state.optimisticMessages.get(sessionId) ?? []) {
    if (row.cmid !== undefined && (row.status === "sending" || row.status === "pending")) {
      armMsgTimers(sessionId, row.cmid);
    }
  }
  commitQueue(sessionId);
}

/** A snapshot can recover an acknowledgement missed on the live stream. Probe
 * a quiet socket too, so a mobile half-open connection replays the same durable
 * id before the send is held as failed. Never close a socket still uploading. */
export function checkUnconfirmedDelivery(sessionId: string, cmid: string): void {
  const bufferedBytes = rt.socket?.bufferedAmount ?? 0;
  deliveryDiagnostic("delivery", sessionId, "anomaly.delayed", { cmid }, "anomaly");
  reportClientLog("warn", "delivery_confirmation_delayed", "Checking an unconfirmed outgoing message", {
    session_id: sessionId, mutation_id: cmid, buffered_bytes: bufferedBytes,
    connected: isConnected(),
  });
  void hydrateSession(sessionId);
  if (bufferedBytes === 0 && Date.now() - liveness.lastMessageAt >= SEND_CHECK_MS) {
    rt.ops.recoverSocket("delivery_unconfirmed");
  }
}

export { clearOptTimers } from "./state";

/** Mutate one optimistic chat bubble's status in place (immutably), or drop it. */
export function patchMessage(sessionId: string, cmid: string, patch: ((m: QueuedMessage) => QueuedMessage) | "drop"): void {
  const list = rt.state.optimisticMessages.get(sessionId);
  if (!list) return;
  const next = patch === "drop"
    ? list.filter((m) => m.cmid !== cmid)
    : list.map((m) => (m.cmid === cmid ? patch(m) : m));
  const map = new Map(rt.state.optimisticMessages);
  if (next.length > 0) map.set(sessionId, next);
  else map.delete(sessionId);
  setInteractiveState({ ...rt.state, optimisticMessages: map });
}

/** Arm the acknowledgement timeout for an optimistic chat bubble. */
function armMsgTimers(sessionId: string, cmid: string): void {
  armEchoTimers(sessionId, cmid);
}

/** Drop confirmed optimistic rows (cmid now in the server set) + clear their
 *  timers. Pure: returns the next map (or the same ref if nothing changed). */
export function reconcileOptimistic(
  current: Map<string, QueuedMessage[]>,
  sessionId: string,
  serverCmids: Set<string | undefined>,
): Map<string, QueuedMessage[]> {
  const list = current.get(sessionId);
  if (!list) return current;
  const kept = list.filter((m) => {
    if (m.cmid !== undefined && serverCmids.has(m.cmid)) {
      // Painting the echo owns the bubble timer, not a different durable
      // mutation using this row identity. Mutation settlement clears its own.
      if (optTimers.get(m.cmid)?.owner !== "mutation") clearOptTimers(m.cmid);
      suppressedInFlight.add(m.cmid);
      echoedOptimisticCmids.delete(m.cmid);
      return false;
    }
    return true;
  });
  if (kept.length === list.length) return current;
  const next = new Map(current);
  if (kept.length > 0) next.set(sessionId, kept);
  else next.delete(sessionId);
  return next;
}

/** Keep an image-bearing optimistic bubble until every prompt block has been
 * echoed. The first envelope is tagged; later image/text blocks are not. */
export function reconcileReadyOptimistic(
  current: Map<string, QueuedMessage[]>,
  sessionId: string,
  timeline: Envelope[],
): Map<string, QueuedMessage[]> {
  const list = current.get(sessionId);
  if (!list) return current;
  const ready = new Set<string | undefined>();
  for (const message of list) {
    if (promptEchoReadyToReplaceOptimistic(message, timeline)) {
      ready.add(message.cmid);
    }
  }
  return ready.size > 0 ? reconcileOptimistic(current, sessionId, ready) : current;
}

/** Retry a failed optimistic chat bubble from THIS device (idempotent — the
 *  daemon dedupes by cmid). Back to `pending`, re-armed. */
export function retryMessage(sessionId: string, cmid: string): void {
  const row = rt.state.optimisticMessages.get(sessionId)?.find((m) => m.cmid === cmid);
  if (!row) return;
  const pending = pendingNamed(sessionId, cmid);
  const preview = previewId(sessionId, cmid);
  if (pending !== undefined || preview !== undefined) {
    retryQueued(sessionId, pending?.id ?? preview ?? cmid);
    return;
  }
  if (row.currentTurn) {
    // A native current-turn operation without its receipt outbox must not
    // turn into an ordinary submit.
    return;
  }
  forgetDeliveryFailure(cmid);
  let sent = false;
  try {
    sent = rt.ops.send({
      type: "submit",
      session_id: sessionId,
      text: row.text,
      content: contentOf(row.text, row.attachments),
      cmid,
    });
  } catch {
    // Same failed local bubble, still available for an explicit retry.
  }
  const attempt = retryDeliveryAttempt(sent);
  patchMessage(sessionId, cmid, (m) => withDelivery(m, attempt.status));
  if (attempt.armConfirmationTimeout) armMsgTimers(sessionId, cmid);
}

/** Discard the local delivery and its durable retry record. A late server echo
 * remains authoritative history; this is not server-side cancellation. */
export async function discardMessage(sessionId: string, cmid: string): Promise<void> {
  const pending = pendingNamed(sessionId, cmid);
  if (pending !== undefined || previewId(sessionId, cmid) !== undefined) {
    if (pending !== undefined) await discardQueued(sessionId, pending.id);
    else await discardQueued(sessionId, cmid);
  }
  // Queue reconciliation intentionally retains chat bubbles until their echo.
  // Explicit discard must also remove that overlay and its local Page root.
  clearOptTimers(cmid);
  forgetDeliveryFailure(cmid);
  patchMessage(sessionId, cmid, "drop");
}

/** Optimistic chat send (submit-when-idle): persist first, show a transcript
 *  bubble, then submit. A closed socket leaves it pending for reconnect. */
export function optimisticMessage(
  sessionId: string,
  text: string,
  attachments: Attachment[],
  origin: DeliveryOrigin = "composer",
  sourceCmid?: string,
): Promise<void> {
  return qAdd("transcript", sessionId, text, attachments, { origin, ...(sourceCmid !== undefined ? { sourceCmid } : {}) });
}
