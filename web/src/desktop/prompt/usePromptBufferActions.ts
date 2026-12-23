import { deliveryDiagnostic } from "../../deliveryUiTelemetry";
import { useLayoutEffect, useRef, useState } from "react";
import type { Attachment } from "../../attachments";
import type { DeliveryTarget } from "../../currentTurnDelivery";
import { cachedDeliveryOptions, readDeliveryOptionsRetrying } from "../../deliveryPolicy";
import {
  clonePendingAttachments,
  deliverDraftRow,
  notifyDeliveryFailure,
  type StagedDeliveryChoice,
  validateStagedTurn,
} from "../../pending/stagedRowDelivery";
import { getConfirmedQueueEditHold } from "../../queueEditingHold";
import {
  confirmedPending,
  moveDraft,
  queuedToDraft,
  currentTurnPrompt,
  notify,
  reorderQueue,
  requestSendQueued,
  waitForPendingEdit,
  wrapUpQueued,
  type QueuedMessage,
} from "../../store";
import { rt, waitForState } from "../../store/state";
import { sameQueuedContent } from "../../store/types";
import type { DesktopPendingBufferHandle } from "../DesktopPendingBufferEditor";
import {
  type DesktopBufferActionsArgs,
  type NewPromptCallbacks,
  type PinnedDeliverySource,
  useDesktopBufferActions,
} from "../useDesktopBufferActions";
import { writableSession } from "../tiling/stageModel";
import { desktopCompositionActive } from "../commands/keyIntent";
import {
  destinationUnavailable,
  deliveryCaption,
  requestPromptDelivery,
  usePromptDestination,
} from "./nonMainSend";
import type { PromptDeliveryRequest } from "./usePromptSendController";

export interface V4NewPromptCallbacks extends NewPromptCallbacks {
  /** DesktopComposer supplies guarded direct delivery; legacy consumers of
   * the shared ComposerDesktopWorkbench still use their existing callbacks. */
  onDeliver?: (request: PromptDeliveryRequest) => boolean;
  subscribeReadiness?: (listener: () => void) => () => void;
  hasUnsentPrompt?: boolean;
  getDraftVersion?: () => object;
  onCompositionStart?: (() => void) | undefined;
  onCompositionEnd?: (() => void) | undefined;
}

type DeliveryChoice = StagedDeliveryChoice | "save_draft";
interface PendingCapture {
  handle: DesktopPendingBufferHandle;
  revision: number;
  text: string;
  attachments: Attachment[];
  row: QueuedMessage;
  kind: "queued" | "draft";
}

function capturePending(args: DesktopBufferActionsArgs): PendingCapture | null {
  const { activeBuffer, pendingRef, resolvedRow } = args;
  const handle = pendingRef.current;
  if (
    activeBuffer.kind === "new" ||
    handle?.isScheduled() ||
    !handle?.isSendable() ||
    handle.isEncoding() ||
    handle.editor()?.isComposing?.() ||
    desktopCompositionActive()
  )
    return null;
  if (!resolvedRow) {
    deliveryDiagnostic(
      "draft",
      args.sessionId,
      "anomaly.source_vanished",
      { mode: activeBuffer.kind },
      "anomaly",
    );
    return null;
  }
  return {
    handle,
    revision: handle.revision(),
    text: handle.getText(),
    attachments: clonePendingAttachments(handle.getAttachments()),
    kind: activeBuffer.kind,
    row: resolvedRow,
  };
}

function stillOwnsPending(args: DesktopBufferActionsArgs, capture: PendingCapture): boolean {
  return (
    args.pendingRef.current === capture.handle &&
    capture.handle.revision() === capture.revision &&
    !capture.handle.editor()?.isComposing?.() &&
    !desktopCompositionActive()
  );
}

function findMatchingDraft(sessionId: string, row: QueuedMessage): QueuedMessage | null {
  return (
    rt.state.drafts
      .get(sessionId)
      ?.find(
        (item) =>
          (item.id === row.id || (row.cmid && item.cmid === row.cmid)) &&
          !item.schedule &&
          (item === row || sameQueuedContent(item, row)),
      ) ?? null
  );
}

async function saveCapturedRow(
  args: DesktopBufferActionsArgs,
  capture: PendingCapture,
): Promise<QueuedMessage | null> {
  if (!(await capture.handle.save({ silent: true })) || !stillOwnsPending(args, capture))
    return null;
  const row = capture.row;
  if (!row.id.startsWith("opt-")) await waitForPendingEdit(args.sessionId, row.id);
  if (!stillOwnsPending(args, capture)) return null;
  // A draft may have acquired its authoritative ID during the save. Keep the
  // original creation identity rather than activating a copy of the text.
  if (capture.kind === "draft") {
    const current = findMatchingDraft(args.sessionId, {
      ...row,
      text: capture.text.trimEnd(),
      attachments: capture.attachments,
    });
    if (!current || current.schedule) throw new Error("This draft is no longer available.");
    return current;
  }
  return row;
}

/** Move the original row, never copy/send/delete. A queued row first becomes
 * a durable draft. Confirm both ends of the existing move before activating
 * it; an uncertain or changed row remains parked instead of being resent. */
export async function retargetStagedPrompt(
  from: string,
  to: string,
  kind: "queued" | "draft",
  row: QueuedMessage,
  mode: StagedDeliveryChoice,
  target: DeliveryTarget | undefined,
  checkpoint: boolean,
): Promise<void> {
  const matches = (item: QueuedMessage) =>
    item.id === row.id && item.cmid === row.cmid && !item.schedule && sameQueuedContent(item, row);
  const read = (id: string) => confirmedPending(id)?.drafts.find(matches) ?? null;
  if (mode === "steer" || mode === "wrap_up") {
    target = await validateStagedTurn(
      to,
      "draft",
      mode,
      target ?? (await readDeliveryOptionsRetrying(to)).target ?? undefined,
      checkpoint,
    );
  }
  const source = confirmedPending(from);
  if (!(kind === "queued" ? source?.queue : source?.drafts)?.some(matches))
    throw new Error("The original message changed. Review it again.");
  if (kind === "queued") {
    await queuedToDraft(from, row.id);
    await waitForState(() => !!read(from), "Park queued prompt before moving");
  }
  if (
    !read(from) ||
    destinationUnavailable(
      rt.state.sessionsById.get(to),
      writableSession(rt.state.sessionsById.get(to)),
    )
  )
    throw new Error("The destination or original message is no longer available.");
  moveDraft(from, row.id, to);
  await waitForState(() => !!read(to) && !read(from), "Confirm prompt moved to Main");
  if (
    destinationUnavailable(
      rt.state.sessionsById.get(to),
      writableSession(rt.state.sessionsById.get(to)),
    )
  )
    throw new Error("Main is unavailable; the message is saved in Main's Drafts.");
  if (!(await deliverDraftRow(to, () => read(to), mode, target, checkpoint)))
    throw new Error("The moved draft changed. Review it in Main's Drafts.");
}

async function deliverCapturedRow(
  args: DesktopBufferActionsArgs,
  capture: PendingCapture,
  mode: StagedDeliveryChoice,
  target: DeliveryTarget | undefined,
  nextCheckpoint: boolean,
): Promise<boolean> {
  const { sessionId } = args;
  const row = await saveCapturedRow(args, capture);
  if (!row) return false;
  const ownsSource = () => stillOwnsPending(args, capture);
  if (mode === "steer" || mode === "wrap_up") {
    target = await validateStagedTurn(sessionId, capture.kind, mode, target, nextCheckpoint);
    if (!ownsSource()) return false;
  }
  if (capture.kind === "draft")
    return deliverDraftRow(
      sessionId,
      () => (ownsSource() ? findMatchingDraft(sessionId, row) : null),
      mode,
      target,
      nextCheckpoint,
    );
  if (mode === "steer") {
    await currentTurnPrompt(sessionId, capture.text, capture.attachments, target, nextCheckpoint, {
      kind: "queued",
      id: row.id,
    });
  } else if (mode === "wrap_up") {
    const hold = getConfirmedQueueEditHold(sessionId);
    const editingToken = hold?.id === row.id ? hold.token : undefined;
    await wrapUpQueued(sessionId, row.id, target, editingToken);
  } else if (mode === "front") {
    const queue = rt.state.queues.get(sessionId) ?? args.queue;
    if (!queue.some((item) => item.id === row.id)) return false;
    reorderQueue(sessionId, [
      row.id,
      ...queue.filter((m) => m.id !== row.id && !m.currentTurn).map((m) => m.id),
    ]);
  } else if (mode === "back") {
    const session = rt.state.sessionsById.get(sessionId);
    const status = session?.status ?? args.status;
    if (status !== "busy" && status !== "starting" && !(session?.paused ?? args.paused))
      await requestSendQueued(sessionId, row.id);
    // During a turn (or a drain pause), saving and releasing this row's
    // edit hold preserves its existing queue position.
  }
  return true;
}

interface PickerSource {
  source: PinnedDeliverySource;
  anchor: HTMLElement;
  pending: PendingCapture | null;
  newText: string;
  newDraftVersion?: object | undefined;
}

export function v4ToolbarPresentation(
  base: ReturnType<typeof useDesktopBufferActions>["toolbarPresentation"],
  args: DesktopBufferActionsArgs & { newPrompt: V4NewPromptCallbacks },
  delivering: boolean,
) {
  const { activeBuffer } = args;
  return {
    ...base,
    ...(activeBuffer.kind === "queued"
      ? {
          primaryAction: "submit" as const,
          sendIconKind: "send" as const,
          sendDescription:
            args.status === "busy" || args.status === "starting" || args.paused
              ? "Save changes · stays queued for the next turn"
              : "Save changes and send queued message",
          sendLabel:
            args.status === "busy" || args.status === "starting" || args.paused
              ? ("Queue" as const)
              : ("Send" as const),
        }
      : {}),
    ...(activeBuffer.kind === "draft" && !args.bufferMeta.scheduled
      ? {
          primaryAction: "submit" as const,
          sendIconKind: "send" as const,
          sendLabel: "Deliver…" as const,
          sendDescription: "Save changes and deliver draft",
        }
      : {}),
    canSave:
      activeBuffer.kind === "new"
        ? Boolean(args.newPrompt.onDeliver) && base.sendable
        : base.canSave,
    canForce: base.sendable && !base.pending && !delivering,
    pending: base.pending || delivering,
    progress: base.progress || delivering,
  };
}

function useBufferDelivery(args: DesktopBufferActionsArgs & { newPrompt: V4NewPromptCallbacks }) {
  const destination = usePromptDestination();
  const { activeBuffer, newPrompt, closingRef } = args;
  const [delivering, setDelivering] = useState(false);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const run = (
    mode: DeliveryChoice,
    target?: DeliveryTarget,
    nextCheckpoint = false,
    alreadyCaptured?: PendingCapture | null,
  ): void => {
    if (closingRef.current || desktopCompositionActive()) return;
    if (activeBuffer.kind === "new") {
      if (newPrompt.onDeliver) {
        newPrompt.onDeliver({
          mode:
            mode === "back"
              ? "send"
              : mode === "pause"
                ? "send_and_pause"
                : mode === "steer" && nextCheckpoint
                  ? "tool_boundary"
                  : mode,
          target,
        });
      } else if (mode === "back") newPrompt.onSubmit();
      else if (mode === "front") newPrompt.onJumpFront();
      else if (mode === "steer") newPrompt.onCurrentTurn();
      return;
    }
    if (mode === "save_draft") return;
    const capture = alreadyCaptured ?? capturePending(args);
    if (!capture || !stillOwnsPending(args, capture)) return;
    const cached = cachedDeliveryOptions(args.sessionId)?.target ?? undefined;
    // Capture payload AND the last known target before the first await. If no
    // policy has arrived yet, read once immediately rather than after saving.
    const commit = () => {
      const targetPromise =
        mode === "steer" || mode === "wrap_up"
          ? (target ??
            cached ??
            readDeliveryOptionsRetrying(args.sessionId).then(
              (options) => options.target ?? undefined,
            ))
          : undefined;
      closingRef.current = true;
      setDelivering(true);
      void Promise.resolve(targetPromise)
        .then((capturedTarget) =>
          deliverCapturedRow(args, capture, mode, capturedTarget, nextCheckpoint),
        )
        .then((accepted) => {
          if (accepted && mounted.current && stillOwnsPending(args, capture)) {
            capture.handle.discard();
            args.onCloseBuffer();
          }
        })
        .catch((error: unknown) =>
          notifyDeliveryFailure(error, "Delivery failed."),
        )
        .finally(() => {
          closingRef.current = false;
          if (mounted.current) setDelivering(false);
        });
    };
    const caret = capture.handle.editor()?.getSelection();
    const mainTarget = destination
      ? (cachedDeliveryOptions(destination.main.id)?.target ?? undefined)
      : undefined;
    const sendMain = (id: string) => {
      closingRef.current = true;
      setDelivering(true);
      void saveCapturedRow(args, capture)
        .then(async (row) => {
          if (!row || !stillOwnsPending(args, capture)) return;
          await retargetStagedPrompt(
            args.sessionId,
            id,
            capture.kind,
            {
              ...row,
              text: capture.text.trimEnd(),
              attachments: capture.attachments,
            },
            mode,
            mainTarget,
            nextCheckpoint,
          );
          if (mounted.current && stillOwnsPending(args, capture)) {
            capture.handle.discard();
            args.onCloseBuffer();
            destination?.retargetMain?.();
          }
        })
        .catch((error: unknown) =>
          notify(error instanceof Error ? error.message : "Delivery failed."),
        )
        .finally(() => {
          closingRef.current = false;
          if (mounted.current) setDelivering(false);
        });
    };
    requestPromptDelivery(destination, {
      sessionId: args.sessionId,
      text: capture.text,
      attachmentCount: capture.attachments.length,
      mode:
        capture.kind === "queued" && mode === "back"
          ? "Keep queue position"
          : deliveryCaption(mode, nextCheckpoint),
      valid: () => mounted.current && !closingRef.current && stillOwnsPending(args, capture),
      send: commit,
      sendMain,
      cancel: () =>
        requestAnimationFrame(() => {
          if (caret && stillOwnsPending(args, capture))
            capture.handle.editor()?.focusSelection(caret);
        }),
    });
  };
  return { run, delivering };
}

export function usePromptBufferActions(
  args: DesktopBufferActionsArgs & { newPrompt: V4NewPromptCallbacks },
) {
  const base = useDesktopBufferActions(args);
  const { activeBuffer, newPrompt, pendingRef, sendButtonRef, closingRef } = args;
  const [picker, setPicker] = useState<PickerSource | null>(null);
  const [discard, setDiscard] = useState<DesktopPendingBufferHandle | null>(null);
  const { run, delivering } = useBufferDelivery(args);
  const handleForce = (): void => {
    if (closingRef.current || desktopCompositionActive()) return;
    if (activeBuffer.kind === "new" && (!newPrompt.sendable || newPrompt.pending)) return;
    if (activeBuffer.kind === "new" && !newPrompt.onDeliver) {
      newPrompt.onForce();
      return;
    }
    const anchor = sendButtonRef.current;
    const pending = capturePending(args);
    if (!anchor || (activeBuffer.kind !== "new" && (!pending || pending.handle.isSaving()))) return;
    // The exceptional-width row can scroll as a whole. Keyboard delivery
    // must anchor to the same visible Send edge as a pointer activation.
    anchor.scrollIntoView({ block: "nearest", inline: "nearest" });
    setPicker({
      anchor,
      source: { kind: activeBuffer.kind, row: args.resolvedRow },
      pending,
      newText: newPrompt.getText(),
      newDraftVersion: newPrompt.getDraftVersion?.(),
    });
  };
  const deliverBuffer = (
    mode: DeliveryChoice,
    target?: DeliveryTarget,
    nextCheckpoint = false,
  ): void => {
    const source = picker;
    setPicker(null);
    if (
      !source ||
      source.source.kind !== activeBuffer.kind ||
      (source.pending
        ? !stillOwnsPending(args, source.pending)
        : source.newText !== newPrompt.getText() ||
          source.newDraftVersion !== newPrompt.getDraftVersion?.())
    )
      return;
    run(mode, target, nextCheckpoint, source.pending);
  };
  const handleDiscard = (): void => {
    if (pendingRef.current && !closingRef.current) setDiscard(pendingRef.current);
  };
  const confirmDiscard = (): void => {
    if (discard && pendingRef.current === discard && !closingRef.current) base.handleDiscard();
    setDiscard(null);
  };
  return {
    ...base,
    handleEscape: () => {
      if (!closingRef.current && !desktopCompositionActive()) base.handleEscape();
    },
    deliveryAnchor: picker?.anchor ?? null,
    pinnedDeliverySource: picker?.source ?? null,
    closeDelivery: () => setPicker(null),
    deliverBuffer,
    onStop: () => {
      setPicker(null);
      args.onOpenStop();
    },
    handleForce,
    handleSave: () => {
      if (activeBuffer.kind === "new") run("save_draft");
      else if (!desktopCompositionActive() && !pendingRef.current?.editor()?.isComposing?.())
        base.handleSave();
    },
    handleSubmit: handleForce,
    handleCurrentTurn: () => run("steer"),
    handleJumpFront: () => run("front"),
    handleDiscard,
    discardOpen: discard !== null,
    closeDiscard: () => setDiscard(null),
    confirmDiscard,
    toolbarPresentation: v4ToolbarPresentation(base.toolbarPresentation, args, delivering),
  };
}
