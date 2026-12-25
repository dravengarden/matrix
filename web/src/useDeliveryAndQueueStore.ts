import { useEffect, useMemo, useRef } from "react";
import { queueOrderFromPanel } from "./outgoingDelivery";
import { getQueueEditHoldId, getRemoteQueueEditing } from "./queueEditingHold";
import {
  cancelTurn,
  clearQueue,
  confirmedPending,
  currentTurnPrompt,
  discardQueued,
  hasPendingPriorSends,
  heldDeliveryDetails,
  notify,
  reconcileStagedQueue,
  removeQueued,
  reorderDrafts,
  reorderQueue,
  requestSendQueued,
  retryQueued,
  saveHeldDeliveryAsDraft,
  setPaused,
  setQueueEditing,
  useConnected,
  useHeldDeliveries,
  useSessionObligations,
  useStoreSelector,
  wrapUpQueued,
} from "./store";
import { rt } from "./store/state";
import type { QueuedMessage } from "./store/types";
import { useSortable } from "./useSortable";

export {
  cancelTurn,
  confirmedPending,
  currentTurnPrompt,
  discardQueued,
  hasPendingPriorSends,
  heldDeliveryDetails,
  notify,
  reconcileStagedQueue,
  removeQueued,
  requestSendQueued,
  retryQueued,
  saveHeldDeliveryAsDraft,
  setPaused,
  setQueueEditing,
  useConnected,
  useHeldDeliveries,
  useSessionObligations,
  wrapUpQueued,
};
export type { QueuedMessage };

/** Reorder the visible part of Queue without changing the outgoing head's
 *  place. Explicit Queue first / Send now actions still use the raw order. */
export function reorderPanelQueue(sessionId: string, order: string[]): void {
  const queue = rt.state.queues.get(sessionId);
  reorderQueue(sessionId, queue ? queueOrderFromPanel(queue, order) : order);
}

/** "Clear all" in a panel applies to the rows the user actually confirmed.
 *  When the outgoing head has its own home, clearing the visible tail must
 *  not silently remove that head too. Keep the bulk command for a full list. */
export async function clearPanelQueue(
  sessionId: string,
  items: readonly QueuedMessage[],
): Promise<void> {
  const queue = rt.state.queues.get(sessionId) ?? [];
  if (!queue.length || !items.length || queue.some((row) => row.currentTurn)) return;
  if (queue.every((row) => items.some((item) => item.id === row.id && item.cmid === row.cmid))) {
    await clearQueue(sessionId);
    return;
  }
  for (const item of items) {
    const row = rt.state.queues
      .get(sessionId)
      ?.find((candidate) => candidate.id === item.id && candidate.cmid === item.cmid);
    if (!row || row.currentTurn) continue;
    if (row.status === undefined) await removeQueued(sessionId, row.id);
    else if (row.cmid !== undefined) await discardQueued(sessionId, row.cmid);
  }
}

/** Both pending lists sort the displayed IDs. A drag of the tail must not
 *  acquire a hold that inserts the hidden head after pickup geometry was
 *  measured. A drag in a full queue retains the ordinary edit hold. */
export function usePendingPanelSortable({
  sessionId,
  kind,
  items,
  scrollContainer,
  canHold = true,
}: {
  sessionId: string;
  kind: "queued" | "draft";
  items: readonly QueuedMessage[];
  scrollContainer: () => HTMLElement | null;
  canHold?: boolean;
}) {
  const ids = useMemo(() => items.filter((row) => !row.currentTurn).map((row) => row.id), [items]);
  const pickup = useRef<readonly string[] | null>(null);
  const dragHold = useRef<string | null>(null);
  const samePickup =
    pickup.current?.length === ids.length && pickup.current.every((id, i) => id === ids[i]);
  const releaseDrag = (): void => {
    if (dragHold.current && getQueueEditHoldId(sessionId) === dragHold.current)
      setQueueEditing(sessionId, null);
    dragHold.current = null;
    pickup.current = null;
  };
  useEffect(() => releaseDrag, [sessionId]);
  return useSortable({
    ids,
    scrollContainer,
    optimisticReorder: pickup.current === null || samePickup,
    onReorder: (order) => {
      // The Hub may take a row during the gesture. Never apply a drop based
      // on row indexes measured for a different list.
      if (!samePickup) return;
      if (kind === "queued") reorderPanelQueue(sessionId, order);
      else reorderDrafts(sessionId, order);
    },
    onDragStart: () => {
      pickup.current = ids;
      if (
        kind !== "queued" ||
        !canHold ||
        getQueueEditHoldId(sessionId) ||
        getRemoteQueueEditing(sessionId)
      )
        return;
      const rawHead = rt.state.queues.get(sessionId)?.[0];
      if (rawHead && !items.some((row) => row.id === rawHead.id)) return;
      const head = items.find(
        (row) => !row.currentTurn && !row.schedule && row.status === undefined,
      );
      if (head && !head.id.startsWith("opt-")) {
        dragHold.current = head.id;
        setQueueEditing(sessionId, head.id);
      }
    },
    onDragEnd: releaseDrag,
  });
}

export function useNextAgentQueueState(sessionId: string): {
  queue: readonly QueuedMessage[] | undefined;
  visibleCount: number;
} {
  const queue = useStoreSelector(() => confirmedPending(sessionId)?.queue);
  const visibleCount = useStoreSelector((state) => state.queues.get(sessionId)?.length ?? 0);
  return { queue, visibleCount };
}

export function useSessionPaused(sessionId: string): boolean {
  return useStoreSelector(
    (state) => state.sessions.find((session) => session.id === sessionId)?.paused ?? false,
  );
}

const NOTHING_WAITS: readonly QueuedMessage[] = [];

/** What a person has to see to resume a queue where there is no Prompt. */
export function usePausedQueue(sessionId: string): {
  paused: boolean;
  connected: boolean;
  waiting: readonly QueuedMessage[];
} {
  return {
    paused: useSessionPaused(sessionId),
    connected: useConnected(),
    waiting: useStoreSelector((state) => state.queues.get(sessionId) ?? NOTHING_WAITS),
  };
}

export function usePendingDeliveryActionState(
  sessionId: string,
  queuedMessageId?: string,
): {
  queueCount: number;
  queuePaused: boolean;
  queueSteerCapable: boolean;
  queueWrapUpCapable: boolean;
  queueConnected: boolean;
} {
  // A queued row counts only its predecessors; a draft competes with the
  // whole raw queue, including any outgoing head hidden from the panel.
  const queueCount = useStoreSelector((snapshot) => {
    const queue = snapshot.queues.get(sessionId) ?? [];
    return queuedMessageId === undefined
      ? queue.length
      : Math.max(0, queue.findIndex((row) => row.id === queuedMessageId));
  });
  const queuePaused = useStoreSelector(
    (snapshot) => snapshot.sessions.find((session) => session.id === sessionId)?.paused ?? false,
  );
  const queueSteerCapable = useStoreSelector(
    (snapshot) =>
      snapshot.sessions.find((candidate) => candidate.id === sessionId)?.supports_current_turn ===
      true,
  );
  const queueWrapUpCapable = useStoreSelector(
    (snapshot) =>
      snapshot.sessions.find((candidate) => candidate.id === sessionId)?.wrap_up_steering === true,
  );
  const queueConnected = useConnected();
  return {
    queueCount,
    queuePaused,
    queueSteerCapable,
    queueWrapUpCapable,
    queueConnected,
  };
}
