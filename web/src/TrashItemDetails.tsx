import { Button, Stack, Typography } from "@mui/material";
import { serviceMark } from "./service/serviceFunctions";
import { sessionListProjectLabel } from "./sessionProject";
import {
  describeTrashAge,
  describeTrashRemaining,
  staysInTrash,
  TRASH_URGENT_MS,
  type TrashRow,
} from "./trashModel";

export function dayLabel(days: number): string {
  return days === 1 ? "1 day" : `${days} days`;
}

export function rowTitle(row: TrashRow): string {
  if (row.kind === "trash-folder") return row.folder.name;
  if (row.kind === "trash-session") return row.session.title || "Session";
  if (row.kind === "trash-pinned-doc") return row.doc.title || "Pinned document";
  return row.draft.title || "Draft";
}

function deadlineText(at: number): string {
  return new Date(at).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
}

export function TrashItemDetails({
  row,
  deadline,
  now,
  parentTrashed,
  alone,
  liveSourceSession,
  busy,
  onOpenSession,
  onOpenDraft,
  onOpenPinnedDoc,
  onRestoreAsDraft,
  onConfirmDelete,
}: {
  row: TrashRow;
  deadline: number | null;
  now: number;
  parentTrashed: boolean;
  alone: string | null;
  liveSourceSession: boolean;
  busy: boolean;
  onOpenSession: () => void;
  onOpenDraft?: (() => void) | undefined;
  onOpenPinnedDoc?: (() => void) | undefined;
  onRestoreAsDraft: () => void;
  onConfirmDelete: () => void;
}): React.JSX.Element {
  const kept = row.kind === "trash-session" && row.session.trash_kept === true;
  return (
    <Stack spacing={1}>
      <Typography variant="body2" color="text.secondary">
        {row.trashedAt !== null ? `Deleted ${describeTrashAge(now - row.trashedAt)}` : "In Trash"}
        {row.origin ? ` from ${row.origin}` : parentTrashed ? " with its folder" : ""}.
      </Typography>
      {kept && (
        <Typography variant="body2" color="warning.main">
          Kept: after a backup was restored, only one copy had this session in Trash. It is not
          deleted automatically. To delete it, restore it first, then delete it.
        </Typography>
      )}
      {row.kind === "trash-session" && !kept && staysInTrash(row.session) && (
        <Typography variant="body2" color="text.secondary">
          Kept with its waiting prompts until you restore it. Nothing is deleted.
        </Typography>
      )}
      {deadline !== null && !(row.kind === "trash-session" && staysInTrash(row.session)) && (
        <Typography
          variant="body2"
          color={deadline - now < TRASH_URGENT_MS ? "warning.main" : "text.secondary"}
        >
          Deleted permanently in {describeTrashRemaining(Math.max(0, deadline - now))} (
          {deadlineText(deadline)}).
        </Typography>
      )}
      {row.kind === "trash-session" && (
        <Typography variant="caption" color="text.secondary">
          {sessionListProjectLabel(row.session)} · {row.session.machine_id}. It stays asleep after
          restore and resumes when you send it work.
        </Typography>
      )}
      {row.kind === "trash-folder" && (
        <Typography variant="caption" color="text.secondary">
          Restore brings back the folder with its {String(row.itemCount)} items and subfolders.
        </Typography>
      )}
      {alone !== null && (
        <Typography variant="caption" color="text.secondary">
          Its folder is in Trash too, so restoring only this item puts it in {alone}.
        </Typography>
      )}
      <Stack direction="row" spacing={1} sx={{ pt: 0.5, flexWrap: "wrap" }}>
        {row.kind === "trash-session" && (
          <Button size="small" disabled={busy} onClick={onOpenSession}>
            Restore and open
          </Button>
        )}
        {row.kind === "trash-draft" && liveSourceSession && (
          <Button size="small" disabled={busy} onClick={onRestoreAsDraft}>
            Restore as draft
          </Button>
        )}
        {row.kind === "trash-draft" &&
          !liveSourceSession &&
          row.draft.kind === "document" &&
          onOpenDraft && (
            <Button size="small" disabled={busy} onClick={onOpenDraft}>
              Restore and open
            </Button>
          )}
        {row.kind === "trash-pinned-doc" && onOpenPinnedDoc && <Button size="small" disabled={busy} onClick={onOpenPinnedDoc}>Open snapshot</Button>}
        {!kept && (
          <Button
            size="small"
            color="error"
            disabled={busy}
            {...(row.kind === "trash-session" ? serviceMark("session.deletePermanently", row.session.id) : {})}
            onClick={onConfirmDelete}
          >
            Delete permanently…
          </Button>
        )}
      </Stack>
    </Stack>
  );
}

/** Actions for one Trash entry: Restore (and open), or delete permanently
 *  after a second, explicit confirmation. */
