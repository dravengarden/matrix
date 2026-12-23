import type { SessionMeta } from "./protocol";

export type ResourceWaitKind = NonNullable<SessionMeta["resource_wait_kind"]>;
type WaitingSession = Pick<SessionMeta, "resource_wait" | "resource_wait_kind">;

/** Another session of the account started just now. Normal, and over by itself. */
export const START_TURN_LABEL = "Waiting for another session to start";

/** Why the queue waits, as the outgoing message says it. */
export function resourceWaitReason(session: WaitingSession): string | undefined {
  if (!session.resource_wait) return undefined;
  return session.resource_wait_kind === "start_turn" ? START_TURN_LABEL : session.resource_wait;
}

/** The same as a sentence of its own: a tooltip or an accessible name. */
export function resourceWaitLabel(session: WaitingSession): string | undefined {
  const reason = resourceWaitReason(session);
  if (!reason || session.resource_wait_kind === "start_turn") return reason;
  return `Waiting for resources: ${reason}`;
}
