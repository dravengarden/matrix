import { apiFetchStatus } from "../api/httpClient";
import { currentTurnReporter, wireMutation } from "../deliveryUiTelemetry";
import { expandMatrixSkillCommand } from "../integration/cowboySkillExpansion";
import { latestClearBoundary } from "../acknowledgedCommand";
import { type Attachment } from "../attachments";
import { composeDraftForStagedAgent } from "../contextPendingPrompt";
import { type CurrentTurnConsumeSource, type CurrentTurnOutcome } from "../currentTurnDelivery";
import { nativeDeliveryReason } from "../nativeDeliveryState";
import { shouldUseTranscriptDelivery } from "../durableDelivery.ts";
import { destinationForPrompt } from "../localFirstDelivery.ts";
import { revealPendingArrival } from "../pendingPanelState";
import { type Delivery } from "../protocol";
import { setQueueEditHold } from "../queueEditingHold";
import { type QueuedSendArgs, queuedSendTarget } from "../queueMutators.ts";
import { SessionActionCancelled, type SessionActionOwner, sessionActionSnapshot } from "../sessionActionWait";
import { ContextNavigationNotice, contextConfigured, loadSessionContext, requireCurrentAgentContext, sendWithContext, type SendWithContextOptions, stagedNextAgent } from "../sessionContext";
import { bulkActivatableDrafts, postWrapUpQueued, wrapUpQueueAddOptions } from "../wrapUpDelivery";
import { type QValue, type QueuedMessage, contentOf, newCmid, sameQueuedContent } from "./types";
import { currentTurnChains, currentTurnRequests, currentTurns, holdStorePresentation, isConnected, notify, qClients, qFailure, qNativeReceipts, qStatus, rt, setInteractiveState, setState, waitForState } from "./state";
import { persistHeld, prepareAuthoredSend } from "./replica";
import { hydrateSession } from "./history";
import { commitQueue, durableQueue, failDelivery, forgetDeliveryFailure, mutateQueueDurably } from "./queueCore";
import { discardQueued, isQueuedSend, optimisticMessage, patchMessage, qAdd, reconcileOptimistic, returnFailedQueued } from "./queueRecovery";

export function transmitCurrentTurn(sessionId: string, id: string, row: QueuedMessage): Promise<void> {
  const existing = currentTurnRequests.get(id);
  if (existing !== undefined) return existing;
  if (rt.productSessionAbandoned || qStatus.get(id) === "failed" ||
    !qClients.get(sessionId)?.pending().some((mutation) => mutation.id === id)) return Promise.resolve();
  const prior = currentTurnChains.get(sessionId) ?? Promise.resolve();
  const next = prior.catch(() => undefined).then(() => performCurrentTurn(sessionId, id, row));
  // Claim synchronously, including time spent behind a predecessor. Reconnect,
  // Retry and reentrant observers all share this exact receipt operation.
  currentTurnRequests.set(id, next);
  currentTurnChains.set(sessionId, next);
  qStatus.set(id, "sending");
  commitQueue(sessionId);
  const cleanup = () => {
    if (currentTurnChains.get(sessionId) === next) currentTurnChains.delete(sessionId);
    if (currentTurnRequests.get(id) === next) currentTurnRequests.delete(id);
    commitQueue(sessionId);
  };
  void next.then(cleanup, cleanup);
  return next;
}

async function performCurrentTurn(sessionId: string, id: string, row: QueuedMessage): Promise<void> {
  const client = qClients.get(sessionId);
  // A request queued behind an earlier receipt poll may have timed out
  // before it even starts. Do not inject it behind a held delivery.
  if (!client?.pending().some((mutation) => mutation.id === id) ||
    qStatus.get(id) === "failed" || rt.productSessionAbandoned) {
    currentTurns.finish(id, "unknown");
    return;
  }
  let outcome: CurrentTurnOutcome = "unknown";
  let terminal = false;
  try {
    const { deliverCurrentTurn } = await import("../currentTurnDelivery");
    // The native request uses HTTP, not the WebSocket. A transient socket
    // reconnect must not consume the originating gesture's one POST.
    if (rt.productSessionAbandoned || !client.pending().some((mutation) => mutation.id === id) ||
      qStatus.get(id) === "failed") return;
    const staged = currentTurns.takePayload(id);
    ({ outcome, terminal } = await deliverCurrentTurn(
      sessionId,
      id,
      staged ? { text: row.text, content: contentOf(row.text, row.attachments), ...staged } : null,
    ));
    if (rt.productSessionAbandoned || !client.pending().some((mutation) => mutation.id === id)) return;
    if (outcome === "injected" || outcome === "submitted" ||
      ((outcome === "not_delivered" || outcome === "turn_unavailable") && row.nativeConsumeSource !== undefined)) {
      // A refused consume_source was never removed by this steer. Retire
      // only the receipt copy; the server owns the original row.
      await retireCurrentTurn(sessionId, id);
      patchMessage(sessionId, id, (message) => {
        const { status: _status, failure: _failure, ...delivered } = message;
        return delivered;
      });
      void hydrateSession(sessionId);
    } else if (outcome === "turn_unavailable" && staged !== null) {
      // Only the page that made the gesture continues it. A receipt first read
      // after a reload may be hours old and stays the owner's decision.
      await continueAsNextTurn(sessionId, id, row);
    } else {
      holdCurrentTurn(sessionId, id, row, outcome, terminal);
    }
  } catch {
    if (!rt.productSessionAbandoned && client.pending().some((mutation) => mutation.id === id)) {
      holdCurrentTurn(sessionId, id, row, outcome, terminal);
    }
  } finally {
    currentTurns.finish(id, outcome);
  }
}

async function retireCurrentTurn(sessionId: string, id: string): Promise<void> {
  await qClients.get(sessionId)?.confirmDurably([id]);
  qStatus.delete(id);
  forgetDeliveryFailure(id);
  persistHeld(sessionId);
}

const continuedSends = new Set<string>();

/** The captured turn ended before this message reached it, and the receipt
 * proves that nothing was delivered. Run the same send next instead of asking
 * for it again. The replacement is durable before the old row retires. */
async function continueAsNextTurn(sessionId: string, id: string, row: QueuedMessage): Promise<void> {
  if (sessionActionSnapshot()) throw new Error("A session action is pending.");
  // A staged Agent or context change was not part of this send.
  await requireCurrentAgentContext(sessionId);
  const session = rt.state.sessionsById.get(sessionId);
  const queue = (rt.state.queues.get(sessionId) ?? []).filter((item) => !item.currentTurn);
  const transcript = session?.paused !== true &&
    shouldUseTranscriptDelivery(sessionDispatchable(sessionId), queue.length === 0);
  // Several late steers keep the order in which they were sent.
  const behindEarlier = queue.some((item) => item.cmid !== undefined && continuedSends.has(item.cmid));
  const cmid = newCmid();
  continuedSends.add(cmid);
  // Swap both rows in one frame.
  const release = holdStorePresentation();
  try {
    await qAdd(transcript ? "transcript" : "queue", sessionId, row.text, row.attachments, {
      cmid,
      mode: behindEarlier ? "back" : "front",
      origin: "composer",
      onSaved: async () => {
        await retireCurrentTurn(sessionId, id);
        commitQueue(sessionId);
        release();
      },
    });
  } finally {
    release();
  }
}

function holdCurrentTurn(sessionId: string, id: string, row: QueuedMessage, outcome: CurrentTurnOutcome, terminal: boolean): void {
  if (terminal && outcome === "turn_unavailable") qNativeReceipts.set(id, "not_delivered");
  else if (terminal && (outcome === "unknown" || outcome === "not_delivered")) qNativeReceipts.set(id, outcome);
  const nativeReceipt = qNativeReceipts.get(id);
  qFailure.set(id, nativeDeliveryReason({ ...row, ...(nativeReceipt !== undefined ? { nativeReceipt } : {}) }) ?? "");
  failDelivery(sessionId, [id]);
}

export async function currentTurnPrompt(
  sessionId: string,
  text: string,
  attachments: Attachment[] = [],
  target?: import("../currentTurnDelivery").DeliveryTarget,
  nextCheckpoint = false,
  consume?: CurrentTurnConsumeSource,
  cmid?: string,
): Promise<void> {
  const session = rt.state.sessionsById.get(sessionId);
  // The turn ended while the owner was choosing Steer: the same send runs next.
  const runNext = (): Promise<void> => consume ? runSourceNext(sessionId, consume)
    : (session?.paused ? submitPrompt : frontPrompt)(sessionId, text, attachments, cmid);
  if (isConnected() && session?.status === "running") return runNext();
  if (!isConnected() || session?.status !== "busy" || !session.supports_current_turn) {
    throw new Error("The current turn is unavailable. Queue this message instead.");
  }
  try { await requireCurrentAgentContext(sessionId); } catch (error) { contextSendError(sessionId, error); }
  const { captureDeliveryTarget, TurnEndedError } = await import("../currentTurnDelivery");
  let captured = target;
  try { captured ??= await captureDeliveryTarget(sessionId); } catch (error) {
    if (error instanceof TurnEndedError) return runNext();
    throw error;
  }
  cmid ??= newCmid();
  const settled = currentTurns.stage(cmid, captured, nextCheckpoint, consume);
  try {
    await qAdd("queue", sessionId, expandMatrixSkillCommand(text.trimEnd()), attachments, {
      cmid, currentTurn: true, nativeDelivery: nextCheckpoint ? "next_checkpoint" : "current_turn",
      ...(consume ? { nativeConsumeSource: consume } : {}),
    });
  } catch (error) {
    currentTurns.cancel(cmid);
    throw error;
  }
  if (settled) {
    const outcome = await settled;
    if (outcome === "turn_unavailable" && consume) return runSourceNext(sessionId, consume);
    if (outcome !== "injected" && outcome !== "submitted") {
      throw new Error(qFailure.get(cmid) ?? "Not delivered to the current turn.");
    }
  }
}

/** A steered saved row whose turn ended still owns its content: run that row
 * next rather than reporting a failed send. */
async function runSourceNext(sessionId: string, source: CurrentTurnConsumeSource): Promise<void> {
  if (source.kind === "draft") return activateDraft(sessionId, source.id, { front: true });
  const rows = (rt.state.queues.get(sessionId) ?? []).filter((item) => !item.currentTurn);
  if (rows[0]?.id === source.id || !rows.some((item) => item.id === source.id)) return;
  const order = [source.id, ...rows.filter((item) => item.id !== source.id).map((item) => item.id)];
  rt.ops.send({ type: "reorder_queue", session_id: sessionId, order });
}

function contextSendError(sessionId: string, error: unknown): never {
  setState({ ...rt.state, lastError: {
    seq: ++rt.errorSeq,
    sessionId: error instanceof ContextNavigationNotice ? error.sessionId : sessionId,
    severity: error instanceof ContextNavigationNotice ? "info" : "error",
    message: error instanceof Error ? error.message : "Could not send with the selected context",
  } });
  throw error;
}

async function sendWithContextNotice(sessionId: string, text: string, content: unknown[], options?: SendWithContextOptions): Promise<boolean> {
  try {
    return await sendWithContext(sessionId, text, content, options);
  } catch (error) {
    contextSendError(sessionId, error);
  }
}

export async function submitPrompt(
  sessionId: string,
  text: string,
  attachments: Attachment[] = [],
  cmid?: string,
): Promise<void> {
  if (sessionActionSnapshot()) throw new Error("Finish or cancel the pending session action before sending.");
  const trimmed = expandMatrixSkillCommand(text.trimEnd());
  if (!trimmed.trim() && attachments.length === 0) return Promise.resolve();
  if (await sendWithContextNotice(sessionId, trimmed, contentOf(trimmed, attachments))) return;
  const sess = rt.state.sessionsById.get(sessionId);
  const dispatchable = sess !== undefined
    && !sess.paused
    && ["running", "exited", "crashed", "interrupted"].includes(sess.status);
  const queueEmpty = (rt.state.queues.get(sessionId)?.length ?? 0) === 0;
  if (shouldUseTranscriptDelivery(dispatchable, queueEmpty)) {
    return optimisticMessage(sessionId, trimmed, attachments, "composer", cmid);
  }
  return qAdd("queue", sessionId, trimmed, attachments, { origin: "composer", ...(cmid ? { cmid } : {}) });
}

export async function wrapUpPrompt(sessionId: string, text: string, attachments: Attachment[] = [], target?: QueuedMessage["wrapUpTarget"], cmid?: string): Promise<void> {
  const settle = currentTurnReporter(sessionId, "wrap_up", Boolean(target), cmid);
  if (sessionActionSnapshot()) { settle("rejected"); throw new Error("Finish or cancel the pending session action before sending."); }
  const trimmed = expandMatrixSkillCommand(text.trimEnd());
  if (!trimmed.trim() && attachments.length === 0) return;
  try { await requireCurrentAgentContext(sessionId); } catch (error) { settle("rejected"); contextSendError(sessionId, error); }
  return qAdd("queue", sessionId, trimmed, attachments, { ...wrapUpQueueAddOptions(sessionId, target), ...(cmid ? { cmid } : {}) }).then(() => { settle("queued"); }, error => { settle("error"); throw error; });
}

export async function wrapUpQueued(sessionId: string, id: string, target?: QueuedMessage["wrapUpTarget"], editingToken?: string): Promise<{ status: "queued" | "dispatched"; hinted: boolean }> {
  if (sessionActionSnapshot()) throw new Error("Finish or cancel the pending session action before sending.");
  try { await requireCurrentAgentContext(sessionId); } catch (error) { contextSendError(sessionId, error); }
  let row = findQueued(sessionId, id);
  if (row === undefined) throw new Error("Queued message no longer exists.");
  const expanded = expandMatrixSkillCommand(row.text);
  if (expanded !== row.text) { await editQueued(sessionId, id, expanded, row.attachments); row = findQueued(sessionId, id); if (!row) throw new Error("Queued message no longer exists."); }
  const resolved = queuedSendTarget(confirmedPending(sessionId)?.queue ?? [], row);
  if (resolved.kind === "local") {
    const localCmid = resolved.cmid;
    await waitForState(() => (confirmedPending(sessionId)?.queue ?? []).some((item) => item.cmid === localCmid), "Confirm queued message");
    const confirmed = (confirmedPending(sessionId)?.queue ?? []).find((item) => item.cmid === localCmid);
    if (!confirmed) throw new Error("Queued message no longer exists.");
    return postWrapUpQueued(sessionId, confirmed.id, target, editingToken);
  }
  return postWrapUpQueued(sessionId, resolved.id, target, editingToken);
}

/** Jump to front of queue without interrupting the running turn. */
export async function frontPrompt(sessionId: string, text: string, attachments: Attachment[] = [], cmid?: string): Promise<void> {
  const trimmed = expandMatrixSkillCommand(text.trimEnd());
  if (!trimmed.trim() && attachments.length === 0) return Promise.resolve();
  if (await sendWithContextNotice(sessionId, trimmed, contentOf(trimmed, attachments))) return;
  const sess = rt.state.sessionsById.get(sessionId);
  const dispatchable = sess !== undefined
    && ["running", "exited", "crashed", "interrupted"].includes(sess.status);
  const queueEmpty = (rt.state.queues.get(sessionId)?.length ?? 0) === 0;
  if (shouldUseTranscriptDelivery(dispatchable, queueEmpty)) {
    return optimisticMessage(sessionId, trimmed, attachments, "composer", cmid);
  } else {
    return qAdd("queue", sessionId, trimmed, attachments, { mode: "front", origin: "composer", ...(cmid ? { cmid } : {}) });
  }
}

function sessionDispatchable(sessionId: string): boolean {
  const sess = rt.state.sessionsById.get(sessionId);
  return sess !== undefined &&
    ["running", "exited", "crashed", "interrupted"].includes(sess.status);
}

function findQueued(sessionId: string, id: string): QueuedMessage | undefined {
  return (rt.state.queues.get(sessionId) ?? []).find((message) => message.id === id);
}

export function confirmedPending(sessionId: string): QValue | undefined {
  return qClients.get(sessionId)?.baseValue();
}

/** Retire only old send attempts whose original message is still in the held queue. */
export async function reconcileStagedQueue(sessionId: string, revision: number): Promise<void> {
  const store = await durableQueue(sessionId);
  const context = await loadSessionContext(sessionId);
  if (!stagedNextAgent(context) || context.revision !== revision) return;
  for (const mutation of store.pending()) {
    if (!isQueuedSend(mutation.name)) continue;
    const { id, row } = mutation.args as { id: string; row: QueuedMessage };
    if (store.baseValue().queue.some((item) => item.id === id && item.cmid === row.cmid)) {
      await returnFailedQueued(sessionId, mutation.id);
    }
  }
  const visible = new Set(store.get().queue.map((row) => row.cmid));
  const confirmed = new Set(store.baseValue().queue.filter((row) => visible.has(row.cmid)).map((row) => row.cmid));
  const optimisticMessages = reconcileOptimistic(rt.state.optimisticMessages, sessionId, confirmed);
  if (optimisticMessages !== rt.state.optimisticMessages) setInteractiveState({ ...rt.state, optimisticMessages });
}

function findDraft(sessionId: string, id: string): QueuedMessage | undefined {
  return (rt.state.drafts.get(sessionId) ?? []).find((message) => message.id === id);
}

async function editPendingRow(
  target: "draft" | "queued",
  sessionId: string,
  id: string,
  text: string,
  attachments: Attachment[],
): Promise<void> {
  const source = target === "draft"
    ? findDraft(sessionId, id)
    : findQueued(sessionId, id);
  if (source === undefined) {
    throw new Error(`Cannot save ${target} edit because the source row is gone`);
  }
  const row: QueuedMessage = {
    ...source,
    text: target === "draft" && !source.schedule ? text.trimEnd() : expandMatrixSkillCommand(text.trimEnd()),
    attachments,
  };
  const sourceCmid = target === "draft" && source.cmid !== undefined && id === `opt-${source.cmid}`
    ? source.cmid
    : undefined;
  const opId = newCmid();
  qStatus.set(opId, "committing");
  try {
    await mutateQueueDurably(sessionId,
      target === "draft" ? "editDraft" : "editQueue",
      sourceCmid !== undefined ? { id, sourceCmid, row } : { id, row },
      opId,
    );
  } catch (error) {
    qStatus.delete(opId);
    commitQueue(sessionId);
    throw error;
  }
  await waitForState(
    (snapshot) => {
      const rows = target === "draft"
        ? snapshot.drafts.get(sessionId)
        : snapshot.queues.get(sessionId);
      const current = rows?.find((message) =>
        message.id === id || (sourceCmid !== undefined && message.cmid === sourceCmid)
      );
      return current !== undefined && sameQueuedContent(current, row);
    },
    target === "draft" ? "Save draft edit" : "Save queued edit",
  );
}

export async function requestSendQueued(sessionId: string, id: string): Promise<void> {
  if (contextConfigured(sessionId)) {
    const context = await loadSessionContext(sessionId);
    if (stagedNextAgent(context)) {
      await prepareAuthoredSend(sessionId, findQueued(sessionId, id)?.cmid);
      let row = findQueued(sessionId, id);
      if (row === undefined) return Promise.resolve();
      const expanded = expandMatrixSkillCommand(row.text);
      if (expanded !== row.text) {
        await editQueued(sessionId, id, expanded, row.attachments);
        row = findQueued(sessionId, id);
        if (!row) return;
      }
      const target = queuedSendTarget(confirmedPending(sessionId)?.queue ?? [], row);
      if (target.kind === "local") {
        throw new Error("Wait for the queued message to finish syncing before sending to the new agent.");
      }
      await sendWithContextNotice(sessionId, row.text, contentOf(row.text, row.attachments), {
        consumeQueuedId: target.id,
      });
      return;
    }
  }
  await requireCurrentAgentContext(sessionId);
  await prepareAuthoredSend(sessionId, findQueued(sessionId, id)?.cmid);
  let row = findQueued(sessionId, id);
  if (row === undefined) return Promise.resolve();
  const expanded = expandMatrixSkillCommand(row.text);
  if (expanded !== row.text) { await editQueued(sessionId, id, expanded, row.attachments); row = findQueued(sessionId, id); if (!row) return; }
  const target = queuedSendTarget(confirmedPending(sessionId)?.queue ?? [], row);
  if (target.kind === "local") {
    if (destinationForPrompt(sessionDispatchable(sessionId), true) === "transcript") {
      await optimisticMessage(sessionId, row.text, row.attachments, "queue", row.cmid);
      await discardQueued(sessionId, target.cmid);
      return;
    }
    return waitForState(
      (snapshot) => (snapshot.queues.get(sessionId) ?? []).some((message) => message.id === id),
      "Send queued message",
    );
  }
  const opId = newCmid();
  const echoCmid = row.cmid ?? opId;
  const presented: QueuedMessage = {
    id: `opt-${opId}`,
    text: row.text,
    attachments: row.attachments,
    cmid: echoCmid,
    origin: "queue",
  };
  qStatus.set(opId, "committing");
  try {
    await mutateQueueDurably(sessionId,
      "sendQueued",
      { id, row: presented, issuedAtMs: Date.now() } satisfies QueuedSendArgs<QueuedMessage>,
      opId,
    );
  } catch (error) {
    qStatus.delete(opId);
    if (!qClients.get(sessionId)?.pending().some((mutation) => mutation.id === echoCmid)) qStatus.delete(echoCmid);
    commitQueue(sessionId);
    throw error;
  }
  await waitForState(
    (snapshot) =>
      !(snapshot.queues.get(sessionId) ?? []).some((message) =>
        message.id === id
      ),
    "Send queued message",
  );
}

// Edit a queued prompt in place — text AND attachments. Clearing both removes it
// (handled server-side).
export function editQueued(
  sessionId: string,
  id: string,
  text: string,
  attachments: Attachment[],
): Promise<void> {
  return editPendingRow("queued", sessionId, id, text, attachments);
}

// Drop one queued prompt.
export async function removeQueued(sessionId: string, id: string): Promise<void> {
  if (findQueued(sessionId, id) === undefined) return;
  return mutateQueueDurably(sessionId,
    "removeQueue",
    { id },
    newCmid(),
  ).then(() =>
    waitForState(
      (snapshot) =>
        !(snapshot.queues.get(sessionId) ?? []).some((message) =>
          message.id === id
        ),
      "Remove queued message",
    )
  );
}

export function clearQueue(sessionId: string): Promise<void> {
  return rt.ops.sendWithAck(
    { type: "clear_queue", session_id: sessionId },
    (snapshot) => (snapshot.queues.get(sessionId)?.length ?? 0) === 0,
    "Clear queue",
  );
}

// "Clear conversation": reset the agent's context (fresh session/new) and
// destructively remove its prior transcript. The daemon emits a fresh
// Clear boundary after clearing memory + durable history. This is
// the Clear composer action — NOT a slash command (no agent exposes `clear`).
export function resetSession(sessionId: string, owner?: SessionActionOwner): Promise<void> {
  const previousBoundary = latestClearBoundary(rt.state.timelines.get(sessionId));
  return rt.ops.sendWithAck(
    { type: "reset_session", session_id: sessionId },
    (snapshot) => latestClearBoundary(snapshot.timelines.get(sessionId)) > previousBoundary,
    "Clear conversation",
    undefined,
    owner,
  ).catch((error: unknown) => {
    if (!(error instanceof SessionActionCancelled)) notify(error instanceof Error ? error.message : "Could not clear the conversation.");
  });
}

// Manually PAUSE / RESUME the queue drain (the ⏸ toggle). Paused holds the
// auto-drain — queued messages don't advance even after the current turn ends —
// without interrupting the running turn. The daemon broadcasts the flag back, so
// every terminal reflects it within a round-trip (non-optimistic, like
// setPaused).
export function setPaused(sessionId: string, paused: boolean): void {
  wireMutation(sessionId, paused ? "pause" : "resume", rt.ops.send({ type: "set_paused", session_id: sessionId, paused }), rt.state.queues.get(sessionId)?.length ?? 0);
}

/** Never enqueue Send & pause until the service confirms the drain is held. */
export async function pauseQueueConfirmed(sessionId: string): Promise<void> {
  if (!isConnected()) throw new Error("Reconnect before sending and pausing.");
  setPaused(sessionId, true);
  await waitForState(
    (snapshot) => snapshot.sessions.some((session) => session.id === sessionId && session.paused),
    "Pause queue",
  );
}

/** Overlay "Retry": re-run the last prompt of an errored/crashed turn. */
export function retryTurn(sessionId: string): void {
  if (sessionActionSnapshot()) return;
  rt.ops.send({ type: "retry_turn", session_id: sessionId });
}

// Hold (or release, with `null`) the session's automatic queue drain while editing.
export function setQueueEditing(sessionId: string, id: string | null): void {
  setQueueEditHold(sessionId, id, rt.ops.send);
}

// --- Draft operations -------------------------------------------------------

// Park the composer's content as a new draft (the "Draft" button). Shows the
// draft INSTANTLY (optimistic), then sends. The card visibly moves from its
// local durability barrier to service confirmation, or waits for reconnect.
// Empty is ignored.
export function addDraft(sessionId: string, text: string, attachments: Attachment[], cmid?: string): Promise<void> {
  const trimmed = text.trimEnd();
  if (!trimmed.trim() && attachments.length === 0) return Promise.resolve();
  return qAdd("drafts", sessionId, trimmed, attachments, cmid ? { cmid } : {});
}

/** A writing-document handoff is a new unsent row. The source document stays
 * independent; the receipt targets exactly this row, never a whole session. */
export async function copyDocumentToSession(sessionId: string, text: string, attachments: Attachment[]): Promise<{ undo: () => Promise<void>; cmid: string }> {
  const cmid = newCmid();
  if (!text.trim() && attachments.length === 0) throw new Error("The draft is empty");
  await qAdd("drafts", sessionId, text, attachments, { cmid });
  return { cmid, undo: () => removeCopiedDraft(sessionId, cmid, text, attachments) };
}

/** Undo a copied unsent row: only while it is unchanged. A row this page just
 *  queued is awaited first; after a reload the Controller is asked directly. */
export async function removeCopiedDraft(sessionId: string, cmid: string, text: string, attachments: readonly Attachment[]): Promise<void> {
  const client = qClients.get(sessionId);
  if (client && client.pending().some((mutation) => mutation.id === cmid)) {
    await waitForState(() => qClients.get(sessionId)?.baseValue().drafts.some((row) => row.cmid === cmid) === true, "Undo copy");
  }
  await removeDraftIfUnchanged(sessionId, cmid, text, attachments);
}

export async function removeDraftIfUnchanged(sessionId: string, identity: string, text: string, attachments: readonly Attachment[]): Promise<void> {
  const path = `/api/sessions/${encodeURIComponent(sessionId)}/draft-copies/${encodeURIComponent(identity)}`;
  const result = await apiFetchStatus(path, { method: "DELETE", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ text, content: contentOf(text, [...attachments]) }) });
  if (!result.ok) throw new Error("This draft was edited, scheduled, sent or removed; it has been kept");
}

// Edit a draft in place (same shape as editQueued). Clearing both fields drops it.
export function editDraft(
  sessionId: string,
  id: string,
  text: string,
  attachments: Attachment[],
): Promise<void> {
  return editPendingRow("draft", sessionId, id, text, attachments);
}

// Drop one draft.
export async function removeDraft(sessionId: string, id: string): Promise<void> {
  if (findDraft(sessionId, id) === undefined) return;
  return mutateQueueDurably(sessionId,
    "removeDraft",
    { id },
    newCmid(),
  ).then(() =>
    waitForState(
      (snapshot) =>
        !(snapshot.drafts.get(sessionId) ?? []).some((message) =>
          message.id === id
        ),
      "Remove draft",
    )
  );
}

// Drop a session's whole draft list ("Clear All" on the drafts panel).
export function clearDrafts(sessionId: string): Promise<void> {
  return rt.ops.sendWithAck(
    { type: "clear_drafts", session_id: sessionId },
    (snapshot) => (snapshot.drafts.get(sessionId)?.length ?? 0) === 0,
    "Clear drafts",
  );
}

export async function activateDraft(sessionId: string, id: string, opts?: { front?: boolean; wrapUp?: boolean; wrapUpTarget?: QueuedMessage["wrapUpTarget"]; editingToken?: string }): Promise<void> {
  await prepareAuthoredSend(sessionId, findDraft(sessionId, id)?.cmid);
  let row = findDraft(sessionId, id);
  if (row === undefined) { if (opts?.wrapUp) throw new Error("Draft no longer exists."); return; }
  const expanded = expandMatrixSkillCommand(row.text);
  if (expanded !== row.text) {
    await editDraft(sessionId, id, expanded, row.attachments);
    const cmid = row.cmid;
    row = findDraft(sessionId, id) ?? (cmid ? rt.state.drafts.get(sessionId)?.find(draft => draft.cmid === cmid) : undefined);
    if (!row) throw new Error("Draft no longer exists.");
    id = row.id;
  }
  if (opts?.wrapUp) { try { await requireCurrentAgentContext(sessionId); } catch (error) { contextSendError(sessionId, error); } }
  else if (await composeDraftForStagedAgent(sessionId, row)) return;
  const front = Boolean(opts?.front || opts?.wrapUp);
  const dest = front ? "queue" : destinationForPrompt(sessionDispatchable(sessionId), (rt.state.queues.get(sessionId)?.length ?? 0) === 0);
  const opId = newCmid();
  const presented: QueuedMessage = { id: `opt-${opId}`, text: row.text, attachments: row.attachments, cmid: opId, origin: "draft", ...(row.serverOrigin !== undefined ? { serverOrigin: row.serverOrigin } : {}) };
  qStatus.set(opId, "committing");
  if (dest !== "transcript") revealPendingArrival({ kind: "queued", id: presented.id, cmid: opId });
  try {
    await mutateQueueDurably(sessionId, "activateDraft", {
      id, row: presented, destination: dest, ...(front ? { front: true } : {}),
      ...(opts?.wrapUp && opts.wrapUpTarget ? { wrapUp: true, wrapUpSessionId: sessionId, wrapUpTarget: opts.wrapUpTarget, ...(opts.editingToken ? { editingToken: opts.editingToken } : {}) } : {}),
      ...(row.cmid !== undefined && id === `opt-${row.cmid}` ? { sourceCmid: row.cmid } : {}),
    }, opId);
  } catch (error) { qStatus.delete(opId); if (dest === "transcript") patchMessage(sessionId, opId, "drop"); else commitQueue(sessionId); throw error; }
  if (opts?.wrapUp) {
    let rejected: string | undefined;
    await waitForState(() => { const f = qFailure.get(opId); if (f !== undefined) { rejected = f; return true; } return !(qClients.get(sessionId)?.pending() ?? []).some((m) => m.id === opId); }, "Wrap up draft");
    if (rejected !== undefined) throw new Error(rejected);
    return;
  }
  await waitForState((snapshot) => !(snapshot.drafts.get(sessionId) ?? []).some((m) => m.id === id), "Send draft");
}

// Send all non-recovery drafts (front-to-back); recovery-* drafts need individual resend.
export function activateAllDrafts(sessionId: string): Promise<void> {
  const drafts = bulkActivatableDrafts(rt.state.drafts.get(sessionId) ?? []);
  return drafts.reduce(
    (previous, draft) => previous.then(() => activateDraft(sessionId, draft.id)),
    Promise.resolve(),
  );
}

// Give a draft a future fire time (or reschedule one). `id` targets an existing
// draft; omit it to CREATE a scheduled draft from the composer's content (a fresh
// cmid dedups a retry). The server auto-activates it at `fireAtMs` — fires even
// with every client offline. Both create and reschedule use the durable queue
// outbox so a PWA release between tapping Save and the server patch cannot lose
// intent.
export async function scheduleDraft(
  sessionId: string,
  opts: { id?: string; text?: string; attachments?: Attachment[]; fireAtMs: number; delivery?: Delivery; cmid?: string },
): Promise<void> {
  const { id, text, attachments, fireAtMs, delivery = "back" } = opts;
  const trimmed = expandMatrixSkillCommand((text ?? "").trimEnd());
  if (id === undefined) {
    return qAdd("scheduled", sessionId, trimmed, attachments ?? [], {
      schedule: { fire_at_ms: fireAtMs, delivery }, ...(opts.cmid ? { cmid: opts.cmid } : {}),
    });
  }
  const source = findDraft(sessionId, id);
  if (source === undefined) {
    return Promise.reject(new Error("Cannot schedule a draft that no longer exists"));
  }
  const row: QueuedMessage = {
    ...source,
    text: text === undefined ? expandMatrixSkillCommand(source.text) : trimmed,
    attachments: attachments ?? source.attachments,
    schedule: { fire_at_ms: fireAtMs, delivery },
  };
  const opId = newCmid();
  qStatus.set(opId, "committing");
  try {
    await mutateQueueDurably(sessionId,
      "rescheduleDraft",
      { id, row },
      opId,
    );
  } catch (error) {
    qStatus.delete(opId);
    commitQueue(sessionId);
    throw error;
  }
  await waitForState(
    (snapshot) =>
      snapshot.drafts.get(sessionId)?.some((draft) =>
        draft.id === id &&
        draft.schedule?.fire_at_ms === fireAtMs &&
        draft.schedule.delivery === delivery
      ) === true,
    "Schedule draft",
  );
}

// Strip the schedule off a draft (it stays a plain parked draft).
export async function unscheduleDraft(sessionId: string, id: string): Promise<void> {
  const source = findDraft(sessionId, id);
  if (source === undefined || source.schedule === undefined) {
    return Promise.resolve();
  }
  const row: QueuedMessage = {
    id: source.id,
    text: source.text,
    attachments: source.attachments,
    ...(source.cmid !== undefined ? { cmid: source.cmid } : {}),
    ...(source.origin !== undefined ? { origin: source.origin } : {}),
  };
  const opId = newCmid();
  qStatus.set(opId, "committing");
  try {
    await mutateQueueDurably(sessionId,
      "unscheduleDraft",
      { id, row },
      opId,
    );
  } catch (error) {
    qStatus.delete(opId);
    commitQueue(sessionId);
    throw error;
  }
  await waitForState(
    (snapshot) =>
      snapshot.drafts.get(sessionId)?.some((draft) =>
        draft.id === id && draft.schedule === undefined
      ) === true,
    "Cancel scheduled draft",
  );
}

export async function waitForPendingEdit(sessionId: string, id: string): Promise<void> {
  const pendingForRow = (): boolean => {
    const baseDraft = qClients.get(sessionId)?.baseValue().drafts.find((r) => r.id === id);
    return (qClients.get(sessionId)?.pending() ?? []).some((m) => {
      if (m.name !== "editQueue" && m.name !== "editDraft") return false;
      const a = m.args as { id?: string; sourceCmid?: string };
      return a.id === id || (a.sourceCmid !== undefined &&
        (id === `opt-${a.sourceCmid}` || baseDraft?.cmid === a.sourceCmid));
    });
  };
  if (!pendingForRow()) return;
  if (!isConnected()) {
    throw new Error("Reconnect before leaving so your saved edit reaches the server, or discard to abandon it.");
  }
  await waitForState(() => !pendingForRow(), "Confirm edit");
}

// Move a queued prompt back to drafts.
export async function queuedToDraft(sessionId: string, id: string): Promise<void> {
  const row = findQueued(sessionId, id);
  if (row === undefined) return Promise.resolve();
  const target = queuedSendTarget(confirmedPending(sessionId)?.queue ?? [], row);
  if (target.kind === "local") {
    await qAdd("drafts", sessionId, row.text, row.attachments, { origin: "queue" });
    await discardQueued(sessionId, target.cmid);
    return;
  }
  const serverId = target.id;
  const opId = newCmid();
  const presented: QueuedMessage = {
    id: serverId,
    text: row.text,
    attachments: row.attachments,
    ...(row.cmid !== undefined ? { cmid: row.cmid } : {}),
    origin: "queue",
    ...(row.schedule !== undefined ? { schedule: row.schedule } : {}),
  };
  qStatus.set(opId, "committing");
  revealPendingArrival({
    kind: "draft",
    id: presented.id,
    ...(presented.cmid !== undefined ? { cmid: presented.cmid } : {}),
  });
  try {
    await mutateQueueDurably(sessionId,
      "returnQueuedToDraft",
      { id: serverId, row: presented },
      opId,
    );
  } catch (error) {
    qStatus.delete(opId);
    if (presented.cmid !== undefined && !qClients.get(sessionId)?.pending().some((mutation) => mutation.id === presented.cmid)) qStatus.delete(presented.cmid);
    commitQueue(sessionId);
    throw error;
  }
}

// Move a draft to another session's drafts (the "parked it in the wrong
// session" fix). Server-authoritative: the daemon relocates the whole message
// and broadcasts both sessions' panels, so every terminal stays in sync.
export function moveDraft(fromSession: string, id: string, toSession: string): void {
  wireMutation(fromSession, "moveDraft", rt.ops.send({ type: "move_draft", session_id: fromSession, id, to_session: toSession }), undefined, id);
}
