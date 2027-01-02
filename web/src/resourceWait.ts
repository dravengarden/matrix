import type { SessionMeta } from "./protocol";

export type ResourceWaitKind = NonNullable<SessionMeta["resource_wait_kind"]>;
export type ResourceWaitAction = NonNullable<SessionMeta["resource_wait_action"]>;
type WaitingSession = Pick<SessionMeta, "resource_wait" | "resource_wait_kind" | "resource_wait_action" | "next_start">;

/** Another session of the account started just now. Normal, and over by itself. */
export const START_TURN_LABEL = "Waiting for another session to start";

/** The session was interrupted; only a person sends the message. */
export const STOPPED_LABEL = "Interrupted. Send this message to go on";

/** What helps when the Machine refused a start for the session's earlier worker. */
export const RELOAD_HELP = "Reload the session runtime to go on";

function sentence(words: string): string {
  return `${words.charAt(0).toUpperCase()}${words.slice(1)}.`;
}

/** Why the queue waits, as the outgoing message says it. */
export function resourceWaitReason(session: WaitingSession): string | undefined {
  if (!session.resource_wait) return undefined;
  if (session.resource_wait_kind === "start_turn") return START_TURN_LABEL;
  if (session.resource_wait_kind === "stopped") return STOPPED_LABEL;
  // These words say already when a reload helps.
  if (session.next_start === "checking") return `${session.resource_wait}.`;
  if (session.resource_wait_action === "reload")
    return `${sentence(session.resource_wait)} ${RELOAD_HELP}`;
  return session.resource_wait;
}

/** The same as a sentence of its own: a tooltip or an accessible name. */
export function resourceWaitLabel(session: WaitingSession): string | undefined {
  const reason = resourceWaitReason(session);
  if (session.resource_wait_action) return reason;
  if (!reason || (session.resource_wait_kind && session.resource_wait_kind !== "transient"))
    return reason;
  return `Waiting for resources: ${reason}`;
}

/** The wait is the session's own, so managing its account does not help. Named
 * here and not in `protocol.ts`, which every worker is built from. */
export function isSessionWait(session: SessionMeta & { resource_wait_scope?: "session" }): boolean {
  return session.resource_wait_scope === "session";
}
