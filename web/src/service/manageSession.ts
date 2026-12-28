import { joinedSession } from "../joinedSession";

/** A change of a whole session on the new Matrix. The adapter reads the session
 * again before it answers, so the page shows what the service stored. */
export type SessionChange =
  | { readonly kind: "rename"; readonly title: string }
  | { readonly kind: "mute"; readonly muted: boolean }
  | { readonly kind: "hibernate" | "trash" | "restore" | "resume" };
type Manage = (
  session: string,
  change: SessionChange,
) => Promise<{ readonly state: "done" | "refused" | "unclear"; readonly reason?: string }>;

export async function manageSession(session: string, change: SessionChange): Promise<void> {
  const manage = (globalThis as { matrixManage?: Manage }).matrixManage;
  const result = await manage?.(session, change);
  if (result?.state !== "done")
    throw new Error(result?.reason ?? "The new Matrix cannot be reached. Nothing was changed.");
}

/** Does the sessions of the new Matrix one by one and returns the others. */
export async function manageJoined(
  sessions: readonly string[],
  kind: "trash" | "restore",
): Promise<string[]> {
  for (const id of sessions) if (joinedSession(id)) await manageSession(id, { kind });
  return sessions.filter((id) => !joinedSession(id));
}
