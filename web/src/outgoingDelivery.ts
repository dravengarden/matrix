import { hasRecoveryDraftForSend } from "./localFirstDelivery";
import type { MachineSummary, SessionMeta } from "./protocol";
import { resourceWaitReason } from "./resourceWait";
import type { QueuedMessage } from "./store/types";
import { isOwnerAuthoredRow } from "./wrapUpDelivery";

// Outgoing presentation of server-queued prompts.
//
// A prompt the Hub accepted but could not hand to the agent yet (the session is
// starting, renewing its context, waiting for resources, or its Machine is
// reconnecting) used to vanish from the conversation into the Queue panel the
// moment the Controller confirmed it, with nothing saying why it waited. When
// the Hub will send the head of the queue by itself, it belongs to the
// transcript, where its outgoing bubble names the wait. Only the head can
// start the next turn; follow-ups belong to the Queue panel throughout.
// This is a presentation partition of the same server queue.

export type OutgoingSession = Pick<
  SessionMeta,
  | "status"
  | "paused"
  | "machine_id"
  | "resource_wait"
  | "resource_wait_kind"
  | "resource_wait_action"
  | "next_start"
  | "history_unavailable"
>;

export interface OutgoingQueueOptions {
  /** A queued row is being edited here or on another device: the Hub holds
   *  the drain, so the queue is not "about to send". */
  held: boolean;
  /** The next prompt starts a new agent; the panel owns that staged flow. */
  agentSwitchPending: boolean;
  /** The Hub removed the previous head; its busy status has not arrived yet. */
  handoffPending?: boolean;
}

/** The Hub drains the queue by itself: the agent is running or starting, or
 *  dispatch is deferred on resource admission or a reconnecting Machine. A
 *  stopped agent with no such wait needs an explicit Send now instead. */
function hubSendsNext(session: OutgoingSession, machines: readonly MachineSummary[]): boolean {
  if (session.history_unavailable) return false;
  if (session.status === "running" || session.status === "starting") return true;
  if (session.status === "busy") return false;
  return Boolean(session.resource_wait) || machineWait(session, machines) !== null;
}

/** The confirmed queue head the Hub will dispatch next by itself. Never skip
 *  an ineligible head: a local row with its own delivery chrome, a row not
 *  written by the owner, a wrap-up or scheduled row, or one without a client
 *  id (its echo could never retire the mirror) belongs in the Queue panel. */
export function outgoingQueueRows(
  session: OutgoingSession | undefined,
  queue: readonly QueuedMessage[],
  machines: readonly MachineSummary[],
  options: OutgoingQueueOptions,
): QueuedMessage[] {
  if (session === undefined || session.paused === true || !hubSendsNext(session, machines))
    return [];
  if (options.held || options.agentSwitchPending || options.handoffPending) return [];
  const head = queue[0];
  if (
    head === undefined ||
    head.status !== undefined ||
    !isOwnerAuthoredRow(head) ||
    head.wrapUp === true ||
    head.schedule !== undefined ||
    head.cmid === undefined
  )
    return [];
  return [head];
}

/** Exact complement of the transcript's claim, in queue order. */
export function queuedPanelRows(
  session: OutgoingSession | undefined,
  queue: readonly QueuedMessage[],
  machines: readonly MachineSummary[],
  options: OutgoingQueueOptions,
): QueuedMessage[] {
  return queue.slice(outgoingQueueRows(session, queue, machines, options).length);
}

/** A frozen local send overlay is no longer the owner once Queue or Drafts
 *  (including the outgoing queue head) holds that client id. */
export function transcriptLocalRows(
  messages: readonly QueuedMessage[],
  pendingCmids: ReadonlySet<string>,
): readonly QueuedMessage[] {
  const remaining = messages.filter(
    (message) => message.cmid === undefined || !pendingCmids.has(message.cmid),
  );
  return remaining.length === messages.length ? messages : remaining;
}

/** A panel reorder permutes only its own rows. The Hub appends omitted IDs,
 *  so submitting just the visible tail would move an outgoing head to the
 *  back. Reinsert omitted rows at their original slots in the live order. */
export function queueOrderFromPanel(
  queue: readonly QueuedMessage[],
  panelOrder: readonly string[],
): string[] {
  const live = queue.filter((row) => !row.currentTurn).map((row) => row.id);
  const liveIds = new Set(live);
  const ordered = [...new Set(panelOrder)].filter((id) => liveIds.has(id));
  const moved = new Set(ordered);
  let index = 0;
  return live.map((id) => (moved.has(id) ? ordered[index++]! : id));
}

/** `turn`: an ordinary wait that ends by itself, so nothing to warn about. */
export type OutgoingWaitTone = "progress" | "waiting" | "turn";

export interface OutgoingWait {
  label: string;
  tone: OutgoingWaitTone;
  /** Nothing but a reload of the session helps, and only a person starts it. */
  reload?: boolean;
}

/** Why an outgoing prompt has not reached the agent yet, most specific first.
 *  The browser's own connection is shown elsewhere; this names the Machine,
 *  the Hub's resource admission and the agent lifecycle behind it. */
export function outgoingWait(
  session: OutgoingSession | undefined,
  machines: readonly MachineSummary[],
): OutgoingWait {
  const machine = machineWait(session, machines);
  if (machine !== null) return machine;
  const reason = session && resourceWaitReason(session);
  if (reason)
    return {
      label: reason,
      tone: session.resource_wait_kind === "start_turn" ? "turn" : "waiting",
      ...(session.resource_wait_action === "reload" && { reload: true }),
    };
  return session?.status === "starting"
    ? { label: "Starting the agent…", tone: "progress" }
    : { label: "Sending…", tone: "progress" };
}

/** The session's Machine is enrolled but not connected to the Controller.
 *  Unknown Machines (registry not loaded) and local sessions never wait. */
export function machineWait(
  session: Pick<OutgoingSession, "machine_id"> | undefined,
  machines: readonly MachineSummary[],
): OutgoingWait | null {
  const machineId = session?.machine_id;
  if (machineId === undefined || machineId === "local") return null;
  const machine = machines.find((item) => item.id === machineId);
  if (machine === undefined || machine.connected) return null;
  const name = machine.display_name || machine.id;
  return machine.status === "updating"
    ? { label: `Waiting for Machine ${name} to finish updating`, tone: "waiting" }
    : { label: `Waiting for Machine ${name} to reconnect`, tone: "waiting" };
}

/** How long a row that left the queue stays on screen waiting for its echo.
 *  The queue patch and the transcript echo travel separately; without this the
 *  bubble could blink out between them. A cancel moves it to drafts instead,
 *  which retires it at once. */
export const OUTGOING_ECHO_GRACE_MS = 8_000;

export interface LingeringOutgoing {
  row: QueuedMessage;
  leftAt: number;
}

/** Carry rows that just left the queue until their echo is presented, the
 *  grace expires, or they reappear (in the queue under a new id after a
 *  deferred dispatch, or as drafts). Matching is by client id, so a requeued
 *  prompt is never shown twice. A row still queued but no longer outgoing is
 *  the Queue panel's alone and never lingers. */
export function retainDepartedOutgoing(
  previousOutgoing: readonly QueuedMessage[],
  lingering: readonly LingeringOutgoing[],
  queue: readonly QueuedMessage[],
  drafts: readonly QueuedMessage[],
  echoed: (row: QueuedMessage) => boolean,
  now: number,
): LingeringOutgoing[] {
  const present = new Set(
    [...queue, ...drafts].flatMap((row) => (row.cmid === undefined ? [] : [row.cmid])),
  );
  const seen = new Set<string>();
  const departed = previousOutgoing.map((row) => ({ row, leftAt: now }));
  return [...lingering, ...departed].filter(({ row, leftAt }) => {
    const cmid = row.cmid;
    if (cmid === undefined || present.has(cmid) || seen.has(cmid)) return false;
    seen.add(cmid);
    return (
      !hasRecoveryDraftForSend(drafts, cmid, row) &&
      !echoed(row) &&
      now - leftAt < OUTGOING_ECHO_GRACE_MS
    );
  });
}
