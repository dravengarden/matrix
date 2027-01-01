import { Box, Typography } from "@mui/material";
import { UI_RADIUS } from "./ui/tokens/designTokens";
import type { SessionMeta } from "./protocol";
import { sessionIsWorking, TRASH_BACKUP_NOTICE } from "./trashModel";
import { SessionActionConfirmSheet } from "./SessionActionConfirmSheet";
import { useSessionActionProgress } from "./useSessionActionProgress";
import type { SessionActionOwner } from "./sessionActionWait";
import { sessionTrashSubject, subSessionLabel } from "./sessions/sessionChildGroups";

/** Desktop always confirms; background work or pinned workers require permanent deletion. */
export function DeleteSessionShell({
  session,
  descendantCount = 0,
  forcePermanent = false,
  onClose,
  onStopAndTrash,
  onDeletePermanently,
}: {
  session: SessionMeta | null;
  descendantCount?: number;
  forcePermanent?: boolean;
  onClose: () => void;
  onStopAndTrash: (owner: SessionActionOwner) => void | Promise<void>;
  onDeletePermanently: (owner: SessionActionOwner) => void | Promise<void>;
}): React.JSX.Element | null {
  const turnRunning = !forcePermanent && session?.status === "busy";
  const permanent = session !== null &&
    (forcePermanent || (!turnRunning && sessionIsWorking(session)));
  const pinnedWithoutKnownTasks = permanent &&
    (forcePermanent || (session.worker_pinned === true && (session.background_tasks ?? 0) === 0));
  const progress = useSessionActionProgress(session !== null, onClose);
  if (!session) return null;
  // Skipping Trash deletes the live session alone; a confirmed Trash move
  // is what establishes the durable batch.
  const subject = sessionTrashSubject(session.title, permanent ? 0 : descendantCount);
  return (
    <SessionActionConfirmSheet
      open
      onClose={progress.dismiss}
      title={permanent
        ? `Delete ${subject} permanently?`
        : turnRunning
        ? `Stop “${session.title || "Untitled session"}” and move it${descendantCount ? ` and its ${subSessionLabel(descendantCount)}` : ""} to Trash?`
        : `Move ${subject} to Trash?`}
      label={permanent ? "Delete permanently" : turnRunning ? "Stop and move to Trash" : "Move to Trash"}
      pendingLabel={permanent ? "Deleting session…" : turnRunning && progress.phase === "preparing" ? "Stopping session…" : "Moving to Trash…"}
      phase={progress.phase}
      onConfirm={() => progress.start(permanent ? onDeletePermanently : onStopAndTrash)}
      confirmProps={{ "data-session-trash-confirm": "true" }}
    >
      {/* Name what is being removed: the title alone can be ambiguous, so
          the project it belongs to follows it. */}
      <Box
        data-delete-session-name
        sx={{ mb: 1.5, px: 1.5, py: 1, borderRadius: `${UI_RADIUS.control}px`, bgcolor: "action.hover", minWidth: 0 }}
      >
        <Typography variant="body1" noWrap title={session.title} sx={{ fontWeight: 600 }}>
          {session.title || "Untitled session"}
        </Typography>
        {session.workspace_name && (
          <Typography variant="caption" color="text.secondary" noWrap sx={{ display: "block" }}>
            {session.workspace_name}
          </Typography>
        )}
      </Box>
      <Typography variant="body2" color="text.secondary">
        {turnRunning
          ? "Its current turn is cancelled. The session then moves to Trash, where it can be restored with its transcript and worktree."
          : pinnedWithoutKnownTasks
          ? "Its worker still has background work or has not reported task state, so it cannot wait in Trash. Deleting it now stops the worker and removes the transcript. This cannot be undone."
          : permanent
          ? "It is still running background work, which cannot wait in Trash. Deleting it now stops that work and removes the transcript. This cannot be undone."
          : "The session moves to Trash, where it can be restored with its transcript and worktree."}
        {permanent && ` ${TRASH_BACKUP_NOTICE}`}
        {descendantCount > 0 && (permanent
          ? ` Its ${subSessionLabel(descendantCount)} will stay live.`
          : ` Its ${subSessionLabel(descendantCount)} move with it and can be restored together. All must be idle.`)}
      </Typography>
    </SessionActionConfirmSheet>
  );
}
