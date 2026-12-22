import type { SessionMeta } from "../protocol";
import { eligibleSidebarSession } from "./sessionChildGroups";

/** The Navigator row that stands for what is on screen. A focused linked
 * child has its own row; a managed call does not, so its owner stays current
 * instead of leaving the list with no selected row. */
export function sidebarCurrentKey(
  rootKey: string | null,
  focusedSessionId: string | null | undefined,
  sessions: ReadonlyMap<string, SessionMeta>,
  parents: ReadonlyMap<string, string>,
): string | null {
  if (!focusedSessionId || !parents.has(focusedSessionId)) return rootKey;
  const child = sessions.get(focusedSessionId);
  return child && eligibleSidebarSession(child) ? focusedSessionId : rootKey;
}
