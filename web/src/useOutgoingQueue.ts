import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import {
  type LingeringOutgoing,
  machineWait,
  OUTGOING_ECHO_GRACE_MS,
  type OutgoingWait,
  outgoingQueueRows,
  outgoingWait,
  queuedPanelRows,
  retainDepartedOutgoing,
} from "./outgoingDelivery";
import type { Envelope, MachineSummary } from "./protocol";
import {
  getQueueEditHoldStatus,
  getRemoteQueueEditing,
  useQueueEditHoldStatus,
  useRemoteQueueEditing,
} from "./queueEditingHold";
import { promptEchoReadyToReplaceOptimistic } from "./sendImagePreviews";
import { pendingAgentSwitch, type SessionContext } from "./sessionContext";
import { subscribe, useStoreSelector } from "./store";
import { rt } from "./store/state";
import type { QueuedMessage } from "./store/types";
import { useAnnouncedSessionContext } from "./useSessionContextCueController";

const EMPTY_ROWS: QueuedMessage[] = [];
const EMPTY_MACHINES: readonly MachineSummary[] = [];

interface QueueProjection {
  hasSession: boolean;
  queue: QueuedMessage[];
  drafts: QueuedMessage[];
  current: readonly QueuedMessage[];
  visible: QueuedMessage[];
  wait: OutgoingWait;
}

/** The Hub publishes dequeue before the busy status. In that gap the next
 *  row is not actually about to send. Share this short-lived observation
 *  between the mounted homes, not separate render histories. A disappearance
 *  with no draft (or requeue of the same cmid) is conservatively a handoff
 *  until busy or the existing echo grace expires. */
function createQueueProjection(sessionId: string, dispose: () => void) {
  let previous: readonly QueuedMessage[] = EMPTY_ROWS;
  let departed: LingeringOutgoing[] = [];
  let contextRevision = -1;
  let appliedRevision = -1;
  let agentSwitchPending = false;
  let snapshot: QueueProjection | undefined;
  let lastInputs: readonly unknown[] = [];
  let timer: ReturnType<typeof setTimeout> | undefined;
  let unsubscribe: (() => void) | undefined;
  const listeners = new Set<() => void>();
  const read = (): QueueProjection => {
    const state = rt.presentedState;
    const session = state.sessionsById.get(sessionId);
    const queue = state.queues.get(sessionId) ?? EMPTY_ROWS;
    const drafts = state.drafts.get(sessionId) ?? EMPTY_ROWS;
    const machines = state.machines ?? EMPTY_MACHINES;
    const held =
      getQueueEditHoldStatus(sessionId) !== "none" || getRemoteQueueEditing(sessionId) !== null;
    const now = Date.now();
    const inputs = [session, queue, drafts, machines, held, agentSwitchPending];
    if (
      snapshot &&
      inputs.every((input, i) => input === lastInputs[i]) &&
      (departed.length === 0 || now - departed[0]!.leftAt < OUTGOING_ECHO_GRACE_MS)
    )
      return snapshot;
    lastInputs = inputs;
    if (!session || session.status === "busy") {
      previous = EMPTY_ROWS;
      departed = [];
    } else departed = retainDepartedOutgoing(previous, departed, queue, drafts, () => false, now);
    const options = { held, agentSwitchPending, handoffPending: departed.length > 0 };
    const outgoing = outgoingQueueRows(session, queue, machines, options);
    // Preserve list identity when unrelated session or Machine metadata changes.
    const sameClaim = snapshot?.queue === queue && snapshot.current.length === outgoing.length;
    const current = sameClaim ? snapshot!.current : outgoing;
    const visible = sameClaim
      ? snapshot!.visible
      : outgoing.length
        ? queuedPanelRows(session, queue, machines, options)
        : queue;
    previous = current;
    const wait = outgoingWait(session, machines);
    const hasSession = session !== undefined;
    if (
      !snapshot ||
      snapshot.hasSession !== hasSession ||
      snapshot.queue !== queue ||
      snapshot.drafts !== drafts ||
      snapshot.current !== current ||
      snapshot.wait.label !== wait.label ||
      snapshot.wait.tone !== wait.tone ||
      snapshot.wait.reload !== wait.reload
    )
      snapshot = { hasSession, queue, drafts, current, visible, wait };
    return snapshot;
  };
  const refresh = (): void => {
    read();
    globalThis.clearTimeout(timer);
    if (departed.length > 0) {
      timer = globalThis.setTimeout(
        refresh,
        Math.max(0, departed[0]!.leftAt + OUTGOING_ECHO_GRACE_MS - Date.now()) + 50,
      );
    }
    for (const listener of listeners) listener();
  };
  return {
    read,
    /** A remount may still be loading an already-announced context. Do not
     * let that consumer disagree with the other home or overwrite a newer
     * applied revision. Publish the resolved context to both before paint. */
    acceptContext(context: SessionContext): void {
      if (
        context.revision < contextRevision ||
        (context.revision === contextRevision && context.applied_revision < appliedRevision)
      )
        return;
      contextRevision = context.revision;
      appliedRevision = context.applied_revision;
      const staged = pendingAgentSwitch(context) !== undefined;
      if (staged === agentSwitchPending) return;
      agentSwitchPending = staged;
      refresh();
    },
    subscribe(listener: () => void): () => void {
      listeners.add(listener);
      if (!unsubscribe) unsubscribe = subscribe(refresh);
      refresh();
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0) return;
        unsubscribe?.();
        unsubscribe = undefined;
        globalThis.clearTimeout(timer);
        // StrictMode can immediately resubscribe to this same observer.
        queueMicrotask(() => {
          if (listeners.size === 0) dispose();
        });
      };
    },
  };
}

const queueProjections = new Map<string, ReturnType<typeof createQueueProjection>>();

/** Both homes subscribe to one projection of the presented store, with
 * the local and remote editing signals and the announced context. */
function useQueueProjection<T>(sessionId: string, select: (projection: QueueProjection) => T): T {
  const context = useAnnouncedSessionContext(sessionId);
  // Holds are external to the product store. Subscribe to their changes too;
  // the shared snapshot reads the current getters, not a render's old values.
  useQueueEditHoldStatus(sessionId);
  useRemoteQueueEditing(sessionId);
  const observer = useMemo(() => {
    const current = queueProjections.get(sessionId);
    if (current) return current;
    const next = createQueueProjection(sessionId, () => {
      if (queueProjections.get(sessionId) === next) queueProjections.delete(sessionId);
    });
    queueProjections.set(sessionId, next);
    return next;
  }, [sessionId]);
  const read = () => select(observer.read());
  const snapshot = useSyncExternalStore(observer.subscribe, read, read);
  useLayoutEffect(() => {
    if (context) observer.acceptContext(context);
  }, [observer, context]);
  return snapshot;
}

export interface OutgoingTranscriptRow {
  row: QueuedMessage;
  /** Left the queue for the agent; waiting only for its echo, no longer cancellable. */
  departed: boolean;
}

export interface OutgoingTranscriptRows {
  rows: readonly OutgoingTranscriptRow[];
  wait: OutgoingWait;
  /** A frozen local optimistic overlay must not outlive a handoff to Queue
   *  or Drafts. The outgoing projection owns any claimed queue head. */
  pendingCmids: ReadonlySet<string>;
}

/** Presentation only. Raw queue rows remain the source for delivery actions,
 *  ordering, pause/resume and recovery. */
export function useVisibleQueueRows(
  sessionId: string,
  detachedRows?: QueuedMessage[],
): QueuedMessage[];
export function useVisibleQueueRows(
  sessionId: string,
  detachedRows: readonly QueuedMessage[],
): readonly QueuedMessage[];
export function useVisibleQueueRows(
  sessionId: string,
  detachedRows?: readonly QueuedMessage[],
): readonly QueuedMessage[] {
  return useQueueProjection(sessionId, (projection) =>
    // Standalone workbenches (stories / browser fixtures) can supply their
    // own rows before there is a store session. With no session the transcript
    // claims nothing; the whole supplied queue belongs to this view.
    !projection.hasSession && detachedRows !== undefined ? detachedRows : projection.visible,
  );
}

/** The conversation itself says why its next message waits. */
export function useHasOutgoingHead(sessionId: string): boolean {
  return useQueueProjection(sessionId, (projection) => projection.current.length > 0);
}

/** The outgoing queue head, plus any row that just left for the agent and
 *  whose echo the presented timeline does not hold yet. */
export function useOutgoingTranscriptRows(
  sessionId: string,
  presentedTimeline: readonly Envelope[],
): OutgoingTranscriptRows {
  const { queue, drafts, current, wait } = useQueueProjection(
    sessionId,
    (projection) => projection,
  );
  const previousRef = useRef<{
    sessionId: string;
    rows: readonly QueuedMessage[];
    lingering: LingeringOutgoing[];
  }>({
    sessionId,
    rows: EMPTY_ROWS,
    lingering: [],
  });
  const [expiry, setExpiry] = useState(0);
  const lingering = useMemo(() => {
    const previous =
      previousRef.current.sessionId === sessionId
        ? previousRef.current
        : { rows: EMPTY_ROWS, lingering: [] };
    // The handoff uses the timeline the transcript actually paints, so a
    // frozen presentation never drops the bubble before its echo appears.
    const next = retainDepartedOutgoing(
      previous.rows,
      previous.lingering,
      queue,
      drafts,
      (row) => promptEchoReadyToReplaceOptimistic(row, presentedTimeline),
      Date.now(),
    );
    previousRef.current = { sessionId, rows: current, lingering: next };
    return next;
    // `expiry` re-evaluates the grace window without any store change.
  }, [sessionId, current, queue, drafts, presentedTimeline, expiry]);
  useEffect(() => {
    if (lingering.length === 0) return undefined;
    const oldest = Math.min(...lingering.map((item) => item.leftAt));
    const timer = globalThis.setTimeout(
      () => setExpiry((value) => value + 1),
      Math.max(0, oldest + OUTGOING_ECHO_GRACE_MS - Date.now()) + 50,
    );
    return () => globalThis.clearTimeout(timer);
  }, [lingering]);
  const rows = useMemo(
    (): OutgoingTranscriptRow[] => [
      ...lingering.map((item) => ({ row: item.row, departed: true })),
      // A stale queue snapshot must not paint an outgoing mirror over a
      // prompt whose echo is already presented as conversation history.
      ...current
        .filter((row) => !promptEchoReadyToReplaceOptimistic(row, presentedTimeline))
        .map((row) => ({ row, departed: false })),
    ],
    [current, lingering, presentedTimeline],
  );
  const pendingCmids = useMemo(
    () =>
      new Set([...queue, ...drafts].flatMap((row) => (row.cmid === undefined ? [] : [row.cmid]))),
    [queue, drafts],
  );
  return useMemo(() => ({ rows, wait, pendingCmids }), [rows, wait, pendingCmids]);
}

/** The Machine wait of a session, or null while its Machine is connected. */
export function useMachineWait(sessionId: string): string | null {
  const session = useStoreSelector((snapshot) => snapshot.sessionsById.get(sessionId));
  const machines = useStoreSelector((snapshot) => snapshot.machines ?? EMPTY_MACHINES);
  return useMemo(() => machineWait(session, machines)?.label ?? null, [session, machines]);
}
