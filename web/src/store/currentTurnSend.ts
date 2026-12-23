import type { Attachment } from "../attachments";
import type { CurrentTurnConsumeSource, DeliveryTarget } from "../currentTurnDelivery";
import { type DeliveryOptions, readDeliveryOptions, readDeliveryOptionsRetrying, sameDeliveryTarget } from "../deliveryPolicy";
import { requireCurrentAgentContext } from "../sessionContext";
import { activateDraft, contextSendError, continuedSends, continuedSendWaits, frontPrompt, outgoingText, submitPrompt } from "./queueActions";
import { qAdd } from "./queueRecovery";
import { currentTurns, isConnected, notify, qFailure, rt } from "./state";
import { newCmid } from "./types";

export async function currentTurnPrompt(
  sessionId: string,
  text: string,
  attachments: Attachment[] = [],
  target?: DeliveryTarget,
  nextCheckpoint = false,
  consume?: CurrentTurnConsumeSource,
  cmid: string = newCmid(),
): Promise<void> {
  // Nothing has left this page yet, so the same send may always run next.
  const runNext = (): Promise<void> =>
    consume ? runSourceNext(sessionId, consume) : runAuthoredNext(sessionId, text, attachments, cmid);
  const captured = await steerTarget(sessionId, target, nextCheckpoint);
  if (captured === null) return runNext();
  try { await requireCurrentAgentContext(sessionId); } catch (error) { contextSendError(sessionId, error); }
  const settled = currentTurns.stage(cmid, captured, nextCheckpoint, consume);
  try {
    await qAdd("queue", sessionId, outgoingText(text), attachments, {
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

/** The turn this send may be offered to, or null when it has to run next.
 *
 * Steering uses HTTP, so a socket that is still reconnecting (a phone back from
 * the background) does not rule it out. But then this page's view of the turn
 * may be old and the network may be gone, and a POST lost there would leave an
 * unknown outcome. A read has no effect, so it decides first. */
async function steerTarget(
  sessionId: string,
  target: DeliveryTarget | undefined,
  nextCheckpoint: boolean,
): Promise<DeliveryTarget | null> {
  const session = rt.state.sessionsById.get(sessionId);
  if (session?.status !== "busy") return null;
  const connected = isConnected();
  if (connected && session.supports_current_turn && target) return target;
  // Do not overtake a steer that already waits for this reconnect.
  if (!connected && continuedSendWaits(sessionId)) return null;
  const options = await readSteerOptions(sessionId);
  if (!options?.steer || !options.target || (nextCheckpoint && !options.controls.next_checkpoint)) return null;
  // The turn the owner chose has ended: never steer a newer one.
  return target === undefined || sameDeliveryTarget(target, options.target) ? options.target : null;
}

/** The live turn, or null when it cannot be read. The read reports its own
 * failure; nothing was sent, so the send stays free to run next. */
export async function readSteerOptions(sessionId: string): Promise<DeliveryOptions | null> {
  try {
    return await (isConnected() ? readDeliveryOptionsRetrying : readDeliveryOptions)(sessionId);
  } catch {
    return null;
  }
}

/** Run a steer that was never offered to a turn as the next turn. The durable
 * outbox holds it while offline, under the identity of the original send. */
export function runAuthoredNext(
  sessionId: string,
  text: string,
  attachments: Attachment[],
  cmid: string,
): Promise<void> {
  const behind = rt.state.sessionsById.get(sessionId)?.paused === true || continuedSendWaits(sessionId);
  continuedSends.add(cmid);
  return (behind ? submitPrompt : frontPrompt)(sessionId, text, attachments, cmid);
}

/** A steered saved row whose turn ended still owns its content: run that row
 * next rather than reporting a failed send. */
async function runSourceNext(sessionId: string, source: CurrentTurnConsumeSource): Promise<void> {
  if (source.kind === "draft") return activateDraft(sessionId, source.id, { front: true });
  const rows = (rt.state.queues.get(sessionId) ?? []).filter((item) => !item.currentTurn);
  if (rows[0]?.id === source.id || !rows.some((item) => item.id === source.id)) return;
  const order = [source.id, ...rows.filter((item) => item.id !== source.id).map((item) => item.id)];
  if (!rt.ops.send({ type: "reorder_queue", session_id: sessionId, order })) {
    notify("You are offline. This message keeps its place in the queue.", "info");
  }
}
