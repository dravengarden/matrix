import { deliveryDiagnostic, deliveryDispatch, observeMutation } from "../deliveryUiTelemetry";
import { actionErrorMessage } from "../actionErrorMessage";
import { cachedDeliveryOptions } from "../deliveryPolicy";
import { durableDeliveryAttempt, sendAfterDurableSnapshot } from "../durableDelivery.ts";
import { type DeliveryStatus, FROZEN_TIMER_SLACK_MS, UNCONFIRMED_DELIVERY_REASON, deliveryDeadlineDeferred, deliveryStallMs, retryDeliveryAttempt } from "../localFirstDelivery.ts";
import { nativeDeliveryReason } from "../nativeDeliveryState";
import { reportClientLog } from "../observability";
import { productSyncDatabase as syncDatabase } from "../productSyncDatabase";
import { type Inbound } from "../protocol";
import { buildQueueMutationCommand } from "../queueMutationCommand";
import { emptyQueueValue } from "../queueMutators.ts";
import { sessionActionSnapshot } from "../sessionActionWait";
import { type ArgsOf, type ReplicatedStore, replicatedStore, snapshotPatch } from "@cowboy/state-sync";
import { DELIVERY_RECHECK_MS, type QValue, type QueuedMessage, SEND_CHECK_MS, SEND_TIMEOUT_MS, contentOf, qMut } from "./types";
import { clearOptTimers, currentTurnRequests, currentTurns, draftDispatches, holdStorePresentation, isConnected, notify, optTimers, qClients, qFailure, qNativeReceipts, qRestores, qSaving, qStatus, queuePreviews, rt, setInteractiveState, stallTimers, suppressedInFlight, syncBase } from "./state";
import { forgetSettledHeld, persistHeld, queueOutboxPersistence, reportSyncStorageFailure, restoreHeld } from "./replica";
import { hydrateSession } from "./history";
import { parkUnconfirmedSend } from "./queueParking";

export function forgetDeliveryFailure(...ids: readonly (string | undefined)[]): void {
  for (const id of ids) {
    if (id !== undefined) {
      qFailure.delete(id);
      qNativeReceipts.delete(id);
    }
  }
}

/** Status belongs to an unresolved operation, not the row it happened to
 * annotate. Rebased edits can carry a stale local status inside their row. */
export function withDelivery(row: QueuedMessage, status: DeliveryStatus | undefined, id = row.cmid): QueuedMessage {
  const nativeReceipt = row.currentTurn && status === "failed" && id !== undefined ? qNativeReceipts.get(id) : undefined;
  const failure = status === "failed"
    ? (id === undefined ? undefined : qFailure.get(id)) ??
      nativeDeliveryReason({ ...row, ...(nativeReceipt !== undefined ? { nativeReceipt } : {}) }) ?? UNCONFIRMED_DELIVERY_REASON
    : undefined;
  if (row.status === status && row.failure === failure && row.nativeReceipt === nativeReceipt) return row;
  const { status: _status, failure: _failure, nativeReceipt: _receipt, ...content } = row;
  return {
    ...content,
    ...(status !== undefined ? { status } : {}),
    ...(failure !== undefined ? { failure } : {}),
    ...(nativeReceipt !== undefined ? { nativeReceipt } : {}),
  };
}

export { observeRecoveredSend, rescueOrphanedDelivery, retireEchoedRecoveryDrafts, saveRecoveredSendAsDraft, settleStaleRowMutation } from "./queueParking";

export function commandForQueueMutation(sessionId: string, m: { name: string; id: string; args: unknown }): Inbound | null {
  return buildQueueMutationCommand(sessionId, m, qClients.get(sessionId)?.baseValue().drafts ?? [], rt.state.sessions, contentOf, cachedDeliveryOptions(sessionId)?.wrap_up_draft_supported === true);
}

export function needsDraftSource(sessionId: string): boolean {
  return qClients.get(sessionId)?.pending().some((mutation) =>
    (qStatus.get(mutation.id) ?? "pending") === "pending" && awaitsDraftSource(sessionId, mutation)
  ) === true;
}

type QueueMutation = { name: string; id: string; args: unknown };

/** The transport callback is reached only after durable admission (also on
 * resend). A late continuation must not revive a confirmed/discarded/held id. */
export function dispatchQueueMutation(sessionId: string, m: QueueMutation, retry = false): void {
  const store = qClients.get(sessionId);
  if (rt.productSessionAbandoned || !store?.pending().some((mutation) => mutation.id === m.id)) return;
  // Reaching dispatch proves the initial durability barrier has landed. A
  // failed row can now be retried normally instead of waiting on admission.
  const previews = queuePreviews.get(sessionId);
  const admitted = previews?.get(m.id)?.admitted === true;
  if (admitted && previews !== undefined) {
    previews.delete(m.id);
    if (!previews.size) queuePreviews.delete(sessionId);
  }
  if (qStatus.get(m.id) === "failed") {
    if (admitted) persistHeld(sessionId);
    return;
  }
  if (draftDispatches.has(m.id)) return;
  if (m.name !== "activateDraft" || qStatus.get(m.id) === "sending" || commandForQueueMutation(sessionId, m) === null) {
    transmitQueueMutation(sessionId, m, retry);
    return;
  }
  draftDispatches.add(m.id);
  qStatus.set(m.id, "committing");
  commitQueue(sessionId);
  void sendAfterDurableSnapshot(store, m.id, () => {
    if (!rt.productSessionAbandoned && qStatus.get(m.id) !== "failed") transmitQueueMutation(sessionId, m, retry);
  })
    .catch((error: unknown) => {
      if (rt.productSessionAbandoned || !store.pending().some((mutation) => mutation.id === m.id)) return;
      qFailure.set(m.id, actionErrorMessage(error, "Draft send could not be saved locally"));
      failDelivery(sessionId, [m.id]);
    }).finally(() => draftDispatches.delete(m.id));
}

function transmitQueueMutation(
  sessionId: string,
  m: QueueMutation,
  retry = false,
): void {
  const row = (m.args as { row?: QueuedMessage }).row;
  if (row?.currentTurn) {
    void rt.ops.transmitCurrentTurn(sessionId, m.id, row);
    return;
  }
  let command: Inbound | null;
  let sent: boolean;
  try {
    command = commandForQueueMutation(sessionId, m);
    sent = command !== null && rt.ops.send(command);
  } catch {
    // A transport/encoding error is not a failed IndexedDB write. The durable
    // mutation is still the recovery source; never let mutateDurably's caller
    // mistake the exception for a rollback.
    qFailure.set(m.id, "Could not send to Matrix. Your local copy is retained.");
    failDelivery(sessionId, [m.id]);
    return;
  }
  deliveryDispatch(sessionId, m.name, m.id, sent, rt.socket);
  if (!qClients.get(sessionId)?.pending().some((mutation) => mutation.id === m.id)) return;
  const attempt = retry && command !== null ? retryDeliveryAttempt(sent) : durableDeliveryAttempt(sent);
  qStatus.set(m.id, attempt.status);
  // commitQueue owns the deadlines, including a missing acknowledgement timer
  // after a replay. Re-sending the same id may not reset its sending deadline.
  commitQueue(sessionId);
  if (retry) persistHeld(sessionId);
  if (command === null && isConnected()) {
    // Lazy socket bootstrap omits unfocused queues. Recover the source id even
    // if the creation patch was lost.
    void hydrateSession(sessionId);
  }
}

// Preserve the live empty base across lazy client creation, including a
// cached outbox discovered after the socket patch.
const emptyQueueVersions = new Map<string, { generation: number; version: number }>();
export function rememberEmptyQueueVersion(sessionId: string, version: number): void {
  const previous = emptyQueueVersions.get(sessionId);
  if (previous?.generation === rt.socketGeneration && previous.version > version) return;
  emptyQueueVersions.set(sessionId, { generation: rt.socketGeneration, version });
}

export function qClient(sessionId: string): ReplicatedStore<QValue, typeof qMut> {
  if (rt.productSessionAbandoned) throw new Error("product sync owner is closed");
  let c = qClients.get(sessionId);
  if (c === undefined) {
    c = replicatedStore<QValue, typeof qMut>({
      clientId: `${syncBase}:queue:${sessionId}`,
      mutators: qMut,
      initial: emptyQueueValue<QueuedMessage>(),
      // Adds send add_draft/submit (cmid = mutation id). Local-first moves send
      // the matching activate/request_send/force/queued_to_draft command. Used
      // both for the initial send (via mutate) and the reconnect resend.
      send: (m): void => dispatchQueueMutation(sessionId, m),
      onChange: (): void => {
        commitQueue(sessionId);
      },
      // Durable outbox: cache {base, pending} per session. On reload we
      // discover recovery queues alongside socket connection; empty settled
      // queues hydrate lazily before use. The per-session queue_resync (force)
      // remains the authority that corrects a stale cached base.
      local: queueOutboxPersistence(sessionId),
    });
    qClients.set(sessionId, c);
    const empty = emptyQueueVersions.get(sessionId);
    emptyQueueVersions.delete(sessionId);
    if (empty?.generation === rt.socketGeneration) {
      c.applyPatch(snapshotPatch(empty.version, emptyQueueValue<QueuedMessage>(), []), { force: true });
    }
    if (rt.didHydrate) {
      void restoreQueue(sessionId).catch((error: unknown) => {
        if (rt.productSessionAbandoned) return;
        const code = reportSyncStorageFailure("sync_outbox_hydrate_failed", `queue:${sessionId}`, "hydrate", error);
        notify(`Local queue could not be restored; check browser storage before sending.${code}`, "warning");
      });
    }
  }
  return c;
}

/** Restore held decisions, then this queue's durable outbox baseline. Held
 *  first: a row the user left unsent must not be resent by a reload. */
export function restoreQueue(sessionId: string): Promise<void> {
  const store = qClient(sessionId); // creating it may register this restore
  const existing = qRestores.get(sessionId);
  if (existing !== undefined) return existing;
  const started = performance.now();
  const restore = restoreHeld(sessionId).catch((error: unknown) => {
    // A lost held record must not fence this queue's writes. Its worst case is
    // a held row that offers an explicit retry instead of staying held.
    deliveryDiagnostic("queue", sessionId, "anomaly.hydrate_failed", { duration_ms: performance.now() - started, reason: "held" }, "anomaly");
    reportSyncStorageFailure("sync_held_restore_failed", `queue:${sessionId}`, "restore-held", error);
    return [] as readonly string[];
  }).then((held) => store.hydrate().then(() => held)).then((held) => {
    if (rt.productSessionAbandoned) return;
    deliveryDiagnostic("queue", sessionId, "outbox.hydrate", { entry_count: store.pending().length, pending_count: store.pending().length, parked_count: held.length, duration_ms: performance.now() - started });
    forgetSettledHeld(sessionId, held);
    commitQueue(sessionId);
    // A Hub refusal reason is not persisted, so a held prompt restored from an
    // earlier page is parked in drafts like a fresh timeout. Not awaited: the
    // draft write itself waits for this restore to finish.
    for (const id of held) parkUnconfirmedSend(sessionId, id, "failed");
    if (rt.socketReady) store.resend();
  }).catch(error => { deliveryDiagnostic("queue", sessionId, "anomaly.hydrate_failed", { duration_ms: performance.now() - started }, "anomaly"); throw error; });
  qRestores.set(sessionId, restore);
  return restore;
}

/** Borrow a session's queue store for a DURABLE write. The outbox rejects a
 *  `save` issued before its own IndexedDB read completed (`outbox_loading`), so
 *  a send tapped moments after a reload — while the queue is still restoring —
 *  would fail with an internal storage code instead of being saved. Adopt the
 *  baseline first; `restoreQueue` is single-flight and a no-op once complete. */
export async function durableQueue(
  sessionId: string,
): Promise<ReplicatedStore<QValue, typeof qMut>> {
  const store = qClient(sessionId);
  await restoreQueue(sessionId);
  return store;
}

export class QueueAdmissionDiscarded extends Error {
  constructor() {
    super("Local delivery was discarded.");
    this.name = "AbortError";
  }
}

export async function mutateQueueDurably<K extends keyof typeof qMut & string>(
  sessionId: string,
  name: K,
  args: ArgsOf<QValue, typeof qMut, K>,
  id: string,
  // Work that must finish before the durable write (restoration, a decision
  // about older held sends). It runs AFTER the preview is painted, so a slow
  // IndexedDB restore never leaves the gesture without visible feedback.
  before?: () => Promise<void>,
  captureId?: string,
) {
  if (rt.productSessionAbandoned) throw new Error("product sync owner is closed");
  const previews = queuePreviews.get(sessionId) ?? new Map();
  const row = (args as { row?: QueuedMessage }).row;
  const preview = {
    project: (value: QValue) =>
      (qMut[name] as (value: QValue, args: unknown) => QValue)(value, args),
    ...(row !== undefined ? { row } : {}),
    admitted: false,
  };
  previews.set(id, preview);
  queuePreviews.set(sessionId, previews);
  qStatus.set(id, "committing");
  commitQueue(sessionId);
  try {
    await before?.();
    if (previews.get(id) !== preview) throw new QueueAdmissionDiscarded();
    const store = await durableQueue(sessionId);
    if (previews.get(id) !== preview) throw new QueueAdmissionDiscarded();
    if (sessionActionSnapshot() && ["submitPrompt", "activateDraft", "sendQueued", "forceQueued"].includes(name)) throw new Error("Finish or cancel the pending session action before sending.");
    return await observeMutation(
      sessionId, name, id, store.get().queue.length,
      () => store.mutateDurably(name, args, id),
      (args as { id?: string }).id ?? row?.id,
      {
        target: name.endsWith("Draft") ? "drafts" : name === "submitPrompt" ? "transcript" : "queue",
        connected: isConnected(),
        attachment_count: row?.attachments.length ?? 0,
      },
      captureId,
    );
  } catch (error) {
    // A preview is not a saved message. Keep the editor/source row as recovery,
    // and remove only the bubble created by this failed outgoing transition.
    if (!rt.productSessionAbandoned && row?.cmid !== undefined &&
      ["submitPrompt", "activateDraft", "sendQueued", "forceQueued"].includes(name)) {
      const optimisticMessages = new Map(rt.state.optimisticMessages);
      const kept = (optimisticMessages.get(sessionId) ?? []).filter((message) =>
        message.cmid !== row.cmid
      );
      if (kept.length) optimisticMessages.set(sessionId, kept);
      else optimisticMessages.delete(sessionId);
      setInteractiveState({ ...rt.state, optimisticMessages });
    }
    throw error;
  } finally {
    if (previews.get(id) === preview) previews.delete(id);
    if (previews.size === 0 && queuePreviews.get(sessionId) === previews) queuePreviews.delete(sessionId);
    if (!rt.productSessionAbandoned) commitQueue(sessionId);
  }
}

/** Eagerly restore cached obligations and visible queues. Empty settled
 * idle snapshots keep their delta baseline on disk until first use. */
export async function hydrateCachedQueues(
  restore = restoreQueue,
  discover = () => syncDatabase.queueSessions(true),
): Promise<void> {
  if (rt.productSessionAbandoned) return;
  const opened = rt.openedSessionId;
  const active = opened === undefined ? Promise.resolve() : restore(opened).catch((error: unknown) => {
    if (!rt.productSessionAbandoned) reportSyncStorageFailure("sync_outbox_hydrate_failed", `queue:${opened}`, "hydrate", error);
  });
  try {
    const sessions = await discover();
    const ordered = sessions.filter(id => id !== opened);
    for (let i = 0; i < ordered.length && !rt.productSessionAbandoned; i += 8) {
      if (i > 0) await new Promise<void>(resolve => setTimeout(resolve, 0));
      if (rt.productSessionAbandoned) break;
      const batch = ordered.slice(i, i + 8);
      const release = holdStorePresentation();
      try {
        const outcomes = await Promise.allSettled(batch.map(restore));
        outcomes.forEach((outcome, index) => {
          if (outcome.status === "rejected") reportSyncStorageFailure(
            "sync_outbox_hydrate_failed", `queue:${batch[index] ?? ""}`, "hydrate", outcome.reason,
          );
        });
      } finally {
        release();
      }
    }
  } finally {
    await active;
  }
}

function sameQueueRows(previous: readonly QueuedMessage[] | undefined, next: readonly QueuedMessage[]): boolean {
  return next.length === 0 ? previous === undefined :
    previous?.length === next.length && next.every((row, i) => previous[i] === row);
}

interface ActiveDelivery {
  id: string;
  row?: QueuedMessage;
  phase: DeliveryStatus;
  mutation?: QueueMutation;
}

/** The authoritative owners of local delivery phases. Previews matter too:
 * dataset discovery and the initial outbox read can stall before pending(). */
function activeDeliveries(sessionId: string): ActiveDelivery[] {
  const deliveries: ActiveDelivery[] = [];
  for (const mutation of qClients.get(sessionId)?.pending() ?? []) {
    const row = (mutation.args as { row?: QueuedMessage }).row;
    deliveries.push({ id: mutation.id, phase: qStatus.get(mutation.id) ?? "pending", mutation, ...(row ? { row } : {}) });
  }
  for (const [id, preview] of queuePreviews.get(sessionId) ?? []) {
    if (!preview.admitted && !deliveries.some((delivery) => delivery.id === id)) {
      deliveries.push({ id, phase: qStatus.get(id) ?? "committing", ...(preview.row ? { row: preview.row } : {}) });
    }
  }
  return deliveries;
}

/** Render queue + drafts for one session: the sync client's view (server base +
 *  rebased optimistic adds), with the local status merged from its owner. */
export function commitQueue(sessionId: string): void {
  const c = qClients.get(sessionId);
  let view: QValue = c ? c.get() : emptyQueueValue<QueuedMessage>();
  const pending = c?.pending() ?? [];
  const previews = queuePreviews.get(sessionId);
  for (const [id, preview] of previews ?? []) {
    if (pending.some((mutation) => mutation.id === id)) {
      // Retain the admission guard until the write resolves, but never paint
      // this preview again, even if a fast acknowledgement removed the op.
      preview.admitted = true;
    } else if (!preview.admitted) {
      view = preview.project(view);
    }
  }
  const deliveries = activeDeliveries(sessionId);
  if (!view.queue.length && !view.drafts.length && !view.inFlight?.length &&
    !deliveries.length &&
    !rt.state.queues.has(sessionId) && !rt.state.drafts.has(sessionId) &&
    !rt.state.optimisticMessages.has(sessionId) && !rt.obligationsBySession.has(sessionId)) {
    reconcileStallWatchdogs(sessionId, deliveries);
    return;
  }
  const pendingRowStatuses = new Map<string, ActiveDelivery>();
  for (const delivery of deliveries) {
    if (delivery.row === undefined) continue;
    pendingRowStatuses.set(delivery.row.id, delivery);
    if (delivery.row.cmid !== undefined) pendingRowStatuses.set(delivery.row.cmid, delivery);
  }
  const ownerOf = (row: QueuedMessage): ActiveDelivery | undefined =>
    pendingRowStatuses.get(row.cmid ?? row.id) ?? pendingRowStatuses.get(row.id);
  const withStatus = (rows: readonly QueuedMessage[]): QueuedMessage[] =>
    rows.map((row) => {
      const owner = ownerOf(row);
      return withDelivery(row, owner?.phase, owner?.id);
    });
  const queues = new Map(rt.state.queues);
  const drafts = new Map(rt.state.drafts);
  const q = withStatus(view.queue);
  const d = withStatus(view.drafts);
  if (q.length > 0) queues.set(sessionId, q);
  else queues.delete(sessionId);
  if (d.length > 0) drafts.set(sessionId, d);
  else drafts.delete(sessionId);
  const inFlightCmids = new Set(
    (view.inFlight ?? []).flatMap((row) => row.cmid === undefined ? [] : [row.cmid]),
  );
  const existing = rt.state.optimisticMessages.get(sessionId) ?? [];
  const kept = existing.filter((message) =>
    message.cmid === undefined ||
    (!suppressedInFlight.has(message.cmid) && !inFlightCmids.has(message.cmid))
  ).map((message) => {
    const owner = ownerOf(message);
    if (owner !== undefined) return withDelivery(message, owner.phase, owner.id);
    // Once the mutation has retired, a retained bubble can only be waiting
    // for its echo, not for an unowned durability barrier.
    return message.status === "committing" ? withDelivery(message, "sending") : message;
  });
  const bubbles = [...kept];
  for (const row of view.inFlight ?? []) {
    if (row.cmid !== undefined && suppressedInFlight.has(row.cmid)) continue;
    if (row.cmid !== undefined && bubbles.some((message) => message.cmid === row.cmid)) {
      continue;
    }
    const owner = ownerOf(row);
    bubbles.push(withDelivery(row, owner?.phase ?? "pending", owner?.id));
  }
  if (!pending.length && !rt.obligationsBySession.has(sessionId) &&
    sameQueueRows(rt.state.queues.get(sessionId), q) &&
    sameQueueRows(rt.state.drafts.get(sessionId), d) &&
    sameQueueRows(rt.state.optimisticMessages.get(sessionId), bubbles)) {
    reconcileStallWatchdogs(sessionId, deliveries);
    return;
  }
  const optimisticMessages = new Map(rt.state.optimisticMessages);
  if (bubbles.length > 0) optimisticMessages.set(sessionId, bubbles);
  else optimisticMessages.delete(sessionId);
  setInteractiveState({ ...rt.state, queues, drafts, optimisticMessages });
  // Arms/retires the stall deadlines alongside the statuses just projected, so
  // no phase this function can paint is left without an owner.
  reconcileStallWatchdogs(sessionId);
}

/** A timeout may also own a preview or a restored mutation with an implicit
 * pending phase. Neither needs to have had a qStatus entry before failing. */
export function failDelivery(sessionId: string, statusIds: readonly string[]): void {
  const failed = activeDeliveries(sessionId).filter((delivery) => statusIds.includes(delivery.id));
  if (!failed.length) return;
  for (const { id, row } of failed) {
    qStatus.set(id, "failed");
    if (row?.currentTurn) {
      if (!qFailure.has(id)) qFailure.set(id, nativeDeliveryReason(row) ?? UNCONFIRMED_DELIVERY_REASON);
      if (!currentTurnRequests.has(id)) currentTurns.finish(id, "unknown");
    }
  }
  deliveryDiagnostic("delivery", sessionId, "anomaly.failed", { entry_count: failed.length }, "anomaly");
  commitQueue(sessionId);
  // A preview may be waiting for restoreHeld itself; do not overwrite the
  // previous page's held decisions before reading its outbox baseline.
  if (failed.some((delivery) => delivery.mutation !== undefined)) persistHeld(sessionId);
}

/** Arm (or adopt) an acknowledgement timeout, whether the mutation still
 * owns the row or a confirmed handoff left a bubble waiting for its echo. */
function armConfirmationTimers(sessionId: string, id: string, owner: "mutation" | "echo"): void {
  const existing = optTimers.get(id);
  if (existing?.session === sessionId && existing.owner === owner && existing.fail !== undefined) return;
  clearOptTimers(id);
  optTimers.set(id, {
    session: sessionId,
    owner,
    check: setTimeout(() => {
      if (isConnected()) rt.ops.checkUnconfirmedDelivery(sessionId, id);
    }, SEND_CHECK_MS),
    fail: armDeliveryDeadline(sessionId, id, owner, SEND_TIMEOUT_MS),
  });
}

export function armQTimers(sessionId: string, id: string): void {
  armConfirmationTimers(sessionId, id, "mutation");
}

export function armEchoTimers(sessionId: string, cmid: string): void {
  // The mutation's deadline must not be displaced by the echo's deadline.
  if (activeDeliveries(sessionId).some((delivery) => delivery.row?.cmid === cmid || delivery.id === cmid)) return;
  armConfirmationTimers(sessionId, cmid, "echo");
}

/** True when a deadline armed at `armedAt` fired without a fair chance to see
 * the echo: the page was frozen, hidden, offline, or has only just resumed. */
function deliveryDeadlineShouldWait(armedAt: number, delayMs: number): boolean {
  return deliveryDeadlineDeferred({
    armedAt,
    delayMs,
    now: Date.now(),
    visible: globalThis.document?.visibilityState !== "hidden",
    connectedSince: isConnected() ? rt.socketReadyAt : null,
    visibleSince: rt.visibleSince,
    settleMs: SEND_CHECK_MS,
  });
}

function armDeliveryDeadline(
  sessionId: string,
  id: string,
  owner: "mutation" | "echo",
  delayMs: number,
): ReturnType<typeof setTimeout> {
  const armedAt = Date.now();
  const timer = setTimeout(() => {
    const timers = optTimers.get(id);
    if (timers?.fail !== timer) return;
    if (rt.productSessionAbandoned) { clearOptTimers(id); return; }
    // While the Controller still stores rows this message may leave yet, so
    // it is late and not unsent.
    if (qSaving.has(sessionId) || deliveryDeadlineShouldWait(armedAt, delayMs)) {
      // Keep the deadline owned even if the snapshot/probe itself fails.
      timers.fail = armDeliveryDeadline(sessionId, id, owner, DELIVERY_RECHECK_MS);
      if (isConnected()) rt.ops.checkUnconfirmedDelivery(sessionId, id);
      return;
    }
    clearOptTimers(id);
    const active = activeDeliveries(sessionId);
    const delivery = active.find((candidate) => candidate.id === id);
    if ((owner === "mutation" && delivery?.phase !== "sending") ||
      (owner === "echo" && active.some((candidate) => candidate.id === id || candidate.row?.cmid === id))) {
      reconcileStallWatchdogs(sessionId, active);
      return;
    }
    deliveryDiagnostic("delivery", sessionId, "anomaly.timeout", { cmid: id }, "anomaly");
    reportClientLog("warn", "delivery_confirmation_timeout", "Outgoing message remains unconfirmed; local copy retained", {
      session_id: sessionId, mutation_id: id, timeout_ms: SEND_TIMEOUT_MS,
    });
    if (owner === "echo") {
      rt.ops.patchMessage(sessionId, id, (row: QueuedMessage) =>
        row.status === "sending" || row.status === "pending" ? withDelivery(row, "failed") : row);
      return;
    }
    failDelivery(sessionId, [id]);
    parkUnconfirmedSend(sessionId, id, "sending");
  }, delayMs);
  return timer;
}

function clearStallTimer(id: string): void {
  const entry = stallTimers.get(id);
  if (entry === undefined) return;
  clearTimeout(entry.timer);
  stallTimers.delete(id);
}

/** An edit or activation whose source draft has not received its server id. */
export function awaitsDraftSource(sessionId: string, m: QueueMutation): boolean {
  return (m.name === "activateDraft" || m.name === "editDraft") &&
    commandForQueueMutation(sessionId, m) === null;
}

const deliveryOwners = new Map<string, ReadonlySet<string>>();

function retireDeliveryStatuses(sessionId: string, owned: ReadonlySet<string>): void {
  for (const id of deliveryOwners.get(sessionId) ?? []) {
    if (owned.has(id)) continue;
    qStatus.delete(id);
    forgetDeliveryFailure(id);
  }
  if (owned.size) deliveryOwners.set(sessionId, owned);
  else deliveryOwners.delete(sessionId);
}

/** Reconcile both kinds of deadlines from the current owners. In particular,
 * a phase may survive a reconnect, a lost timer or a receipt for another op
 * on the same row. A transport callback is no longer the only way to arm it. */
function reconcileStallWatchdogs(sessionId: string, active = activeDeliveries(sessionId)): void {
  const connected = isConnected();
  const watched = new Set<string>();
  const awaitingAck = new Set<string>();
  const owned = new Set<string>();
  const ownedRows = new Set<string>();
  if (!rt.productSessionAbandoned) {
    for (const delivery of active) {
      const { id, row, phase } = delivery;
      owned.add(id);
      if (row?.cmid !== undefined) ownedRows.add(row.cmid);
      // The exact operation owns its bounded HTTP receipt poll, including
      // time queued behind the preceding native send. WS probes/watchdogs
      // cannot re-drive or expire the same operation.
      if (row?.currentTurn && currentTurnRequests.has(id)) continue;
      // A prior-send decision has no storage write in flight. Start a fresh
      // deadline once the person returns control to the outbox.
      if (phase === "committing" && queuePreviews.get(sessionId)?.get(id)?.deciding) continue;
      const delay = deliveryStallMs(phase, connected);
      if (delay === null) continue;
      if (phase === "sending") {
        awaitingAck.add(id);
        armQTimers(sessionId, id);
      } else {
        watched.add(id);
        armStallWatchdog(sessionId, delivery, delay);
      }
    }
    for (const row of rt.state.optimisticMessages.get(sessionId) ?? []) {
      if (row.cmid === undefined || owned.has(row.cmid) || ownedRows.has(row.cmid) ||
        (row.status !== "sending" && row.status !== "pending")) continue;
      awaitingAck.add(row.cmid);
      armEchoTimers(sessionId, row.cmid);
    }
  }
  retireDeliveryStatuses(sessionId, owned);
  for (const [id, entry] of stallTimers) {
    if (entry.session === sessionId && !watched.has(id)) clearStallTimer(id);
  }
  for (const [id, entry] of optTimers) {
    if (entry.session === sessionId && !awaitingAck.has(id)) clearOptTimers(id);
  }
}

function armStallWatchdog(sessionId: string, delivery: ActiveDelivery, delay: number): void {
  const { id, phase } = delivery;
  // Repeated commits/replay of the same phase may not extend its deadline.
  if (stallTimers.get(id)?.phase === phase) return;
  clearStallTimer(id);
  const armedAt = Date.now();
  const timer = setTimeout(() => {
    if (stallTimers.get(id)?.timer !== timer) return;
    stallTimers.delete(id);
    // A local write does not wait on the network, only on a frozen page.
    const wait = phase === "committing"
      ? Date.now() - armedAt > delay + FROZEN_TIMER_SLACK_MS
      : deliveryDeadlineShouldWait(armedAt, delay);
    if (wait) reconcileStallWatchdogs(sessionId);
    else resolveStalledDelivery(sessionId, id, phase);
  }, delay);
  stallTimers.set(id, { session: sessionId, phase, timer });
}

/** Offline pending rows wait; reconnect arms missing deadlines after replay.
 * An initial restore can still be stuck before a queue client even exists. */
export function reconcileStallWatchdogsForEverySession(): void {
  const sessions = new Set([...qClients.keys(), ...queuePreviews.keys(), ...rt.state.optimisticMessages.keys()]);
  for (const sessionId of sessions) reconcileStallWatchdogs(sessionId);
}

/** A connected pending mutation gets one silent, idempotent re-drive before
 * failure. Never bypass an unfinished durability barrier or reorder the row. */
function resolveStalledDelivery(sessionId: string, id: string, phase: DeliveryStatus): void {
  if (rt.productSessionAbandoned) return;
  const delivery = activeDeliveries(sessionId).find((candidate) => candidate.id === id);
  if (delivery === undefined || delivery.phase !== phase) return;
  if (phase === "committing") {
    qFailure.set(id, "Couldn't finish saving on this device. Retry or discard.");
    // Keep the barrier guard: Retry may wait on the existing write, but must
    // never send it before it is durable or start a competing continuation.
  } else if (isConnected() && delivery.mutation !== undefined &&
    !queuePreviews.get(sessionId)?.has(id) && !draftDispatches.has(id)) {
    dispatchQueueMutation(sessionId, delivery.mutation);
    const current = activeDeliveries(sessionId).find((candidate) => candidate.id === id);
    if (current === undefined || current.phase !== phase) return;
    if (awaitsDraftSource(sessionId, delivery.mutation)) {
      qFailure.set(id, "Draft source could not be synchronized. Retry when connected.");
    }
  } else if (!isConnected()) {
    return;
  }
  failDelivery(sessionId, [id]);
  parkUnconfirmedSend(sessionId, id, phase);
}
