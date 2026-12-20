// A surface outside the session app (the Mobile sync sheet, a notification)
// can ask the app to open one session exactly as a sessions-list tap would:
// the app owns navigation, drawer settling and the persisted active id.
export const PICK_SESSION_EVENT = "cowboy:pick-session";
import type { SessionMeta } from "./protocol";
import type { SuccessorHandoff } from "./successorHandoff";

export interface PickSessionDetail {
  readonly id: string;
  readonly session?: SessionMeta;
  /** Set when `session` was just created from the session on screen. */
  readonly handoff?: SuccessorHandoff;
}

export function requestPickSession(id: string, session?: SessionMeta, handoff?: SuccessorHandoff): void {
  globalThis.dispatchEvent(
    new CustomEvent<PickSessionDetail>(PICK_SESSION_EVENT, { detail: { id, ...(session ? { session } : {}), ...(handoff ? { handoff } : {}) } }),
  );
}

export function pickSessionDetail(event: Event): string | null {
  const detail = (event as CustomEvent<Partial<PickSessionDetail>>).detail;
  return typeof detail?.id === "string" && detail.id !== "" ? detail.id : null;
}
