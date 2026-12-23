import type { Attachment } from "../attachments";
import type { DeliveryTarget } from "../currentTurnDelivery";
import { cachedDeliveryOptions, readDeliveryOptionsRetrying } from "../deliveryPolicy";
import type { Delivery } from "../protocol";
import { activateDraft, currentTurnPrompt, pauseQueueConfirmed } from "../store";
import { notify, rt } from "../store/state";
import { type QueuedMessage, sameQueuedContent } from "../store/types";

export type StagedDeliveryChoice = Delivery | "steer" | "wrap_up" | "pause";

/** Capture mutable metadata, sharing immutable string payloads. */
export function clonePendingAttachments(attachments: readonly Attachment[]): Attachment[] {
  return attachments.map((attachment) => ({
    ...attachment,
    block: {
      ...attachment.block,
      ...(attachment.block.resource && typeof attachment.block.resource === "object"
        ? { resource: { ...attachment.block.resource } }
        : {}),
    },
  }));
}

/** Native steer consumes the original staged row on the Controller's receipt;
 * ordinary promotion uses its atomic activateDraft command (never copy/send
 * then delete). Both list and edit-buffer actions share this transition. */
export async function deliverDraftRow(
  sessionId: string,
  readSource: () => QueuedMessage | null,
  mode: StagedDeliveryChoice,
  target?: DeliveryTarget,
  nextCheckpoint = false,
  {
    activate = activateDraft,
    steer = currentTurnPrompt,
    pause = pauseQueueConfirmed,
  }: {
    activate?: typeof activateDraft;
    steer?: typeof currentTurnPrompt;
    pause?: typeof pauseQueueConfirmed;
  } = {},
): Promise<boolean> {
  const initial = readSource();
  if (!initial || initial.schedule) return false;
  if (mode === "pause") await pause(sessionId);
  // Pausing has an acknowledgement barrier; resolve the same draft again
  // rather than activating stale content or a pre-materialization ID.
  const row = mode === "pause" ? readSource() : initial;
  if (!row || row.schedule) return false;
  if (mode === "steer") {
    // A current-turn consume requires a real server row ID.
    if (row.id.startsWith("opt-"))
      throw new Error("Wait for the draft to finish syncing before steering.");
    await steer(
      sessionId,
      row.text,
      clonePendingAttachments(row.attachments),
      target,
      nextCheckpoint,
      {
        kind: "draft",
        id: row.id,
      },
    );
  } else if (mode === "wrap_up") {
    if (!target) throw new Error("Wrap up is no longer available.");
    await activate(sessionId, row.id, { front: true, wrapUp: true, wrapUpTarget: target });
  } else await activate(sessionId, row.id, mode === "front" ? { front: true } : undefined);
  return true;
}

/** A steer that came too late. Its row keeps its place in the queue and runs
 * from there, so the owner learns what happened and has nothing to repair. */
export class QueuedSteerTooLate extends Error {
  constructor() {
    super("That turn has ended. This message runs from the queue instead.");
  }
}

export function notifyDeliveryFailure(error: unknown, fallback: string): void {
  const message = error instanceof Error ? error.message : fallback;
  notify(message, error instanceof QueuedSteerTooLate ? "info" : "error");
}

/** Resolve admission against the exact turn (captured before saving a
 * pending edit); do not steer or wrap up into a subsequent worker/turn. */
export async function validateStagedTurn(
  sessionId: string,
  kind: "queued" | "draft",
  mode: "steer" | "wrap_up",
  target: DeliveryTarget | undefined,
  nextCheckpoint: boolean,
): Promise<DeliveryTarget> {
  const options = await readDeliveryOptionsRetrying(sessionId);
  if (
    !target ||
    !options.target ||
    target.worker_epoch !== options.target.worker_epoch ||
    target.turn_id !== options.target.turn_id
  ) {
    if (kind === "queued" && mode === "steer") throw new QueuedSteerTooLate();
    throw new Error("The active turn changed. Review this message before sending.");
  }
  if (mode === "steer") {
    if (!options.steer || (nextCheckpoint && !options.controls.next_checkpoint))
      throw new Error("Steer is unavailable.");
  } else if (
    !options.wrap_up_steering ||
    options.paused ||
    !(kind === "queued" ? options.wrap_up_queued_supported : options.wrap_up_draft_supported)
  )
    throw new Error("Wrap up is unavailable.");
  return target;
}

/** A list picker can offer Steer before its read completes. Capture the
 * best-known target before validating against the live turn, as on Desktop. */
export async function validateListedStagedTurn(
  sessionId: string,
  kind: "queued" | "draft",
  mode: "steer" | "wrap_up",
  target: DeliveryTarget | undefined,
  nextCheckpoint: boolean,
): Promise<DeliveryTarget> {
  const captured =
    target ??
    cachedDeliveryOptions(sessionId)?.target ??
    (await readDeliveryOptionsRetrying(sessionId)).target ??
    undefined;
  return validateStagedTurn(sessionId, kind, mode, captured, nextCheckpoint);
}

/** Only the same confirmed, unscheduled draft the user saw may be delivered.
 * Resolve against live state, not a potentially frozen presentation. */
export function matchingDraftDeliverySource(
  rows: readonly QueuedMessage[],
  expected: QueuedMessage,
): QueuedMessage | null {
  const confirmed = (row: QueuedMessage) =>
    !row.currentTurn && !row.schedule && row.status === undefined && !row.id.startsWith("opt-");
  if (!confirmed(expected)) return null;
  return (
    rows.find(
      (row) =>
        row.id === expected.id &&
        row.cmid === expected.cmid &&
        confirmed(row) &&
        (row === expected || sameQueuedContent(row, expected)),
    ) ?? null
  );
}

export async function deliverListedDraft(
  sessionId: string,
  expected: QueuedMessage,
  mode: StagedDeliveryChoice,
  target?: DeliveryTarget,
  nextCheckpoint = false,
): Promise<void> {
  const readSource = () =>
    matchingDraftDeliverySource(rt.state.drafts.get(sessionId) ?? [], expected);
  const changed = () =>
    new Error("This draft changed or is no longer available. Review it before sending.");
  if (!readSource()) throw changed();
  if (mode === "steer" || mode === "wrap_up")
    target = await validateListedStagedTurn(sessionId, "draft", mode, target, nextCheckpoint);
  if (!(await deliverDraftRow(sessionId, readSource, mode, target, nextCheckpoint)))
    throw changed();
}
