import { joinedSession } from "./joinedSession";
import type { SessionMeta } from "./protocol";
import { documentNotice } from "./documents/DocumentNotifications";
import { isPinnedTrashRefusal } from "./trashModel";
import { recordUndo } from "./undoActions";
import { sessionTrashSubject } from "./sessions/sessionChildGroups";
export function movedToTrash(
  session: SessionMeta,
  move: Promise<void>,
  options?: { onPinnedRefusal?: () => void; descendantCount?: number },
): Promise<void> {
  const title = session.title || "Session";
  return move.then(() => {
    // Only the root belongs in Undo: the Controller restores the still-trashed
    // batch, and an independently restored child must not block this step.
    recordUndo(`${sessionTrashSubject(title, options?.descendantCount ?? 0)} moved to Trash`, [{ kind: "restore_trash", sessions: [session.id] }]);
  }).catch((error: unknown) => {
    if (error instanceof Error && error.name === "SessionActionCancelled") return;
    if (options?.onPinnedRefusal && !joinedSession(session.id) && isPinnedTrashRefusal(error)) {
      options.onPinnedRefusal();
      return;
    }
    documentNotice(error instanceof Error ? error.message : `Could not move "${title}" to Trash.`);
  });
}
