import { DeleteForeverOutlined, History, RestoreFromTrashOutlined } from "@mui/icons-material";
import { Button, MenuItem, Stack, TextField, Typography } from "@mui/material";
import { useEffect, useState } from "react";
import { documentNotice } from "./documents/DocumentNotifications";
import { restoreSessionDraftFromTrash } from "./documents/sessionDraftTrash";
import { Kbd, useConfirmEnter } from "./Kbd";
import { ENTER_LABEL, MOD_LABEL } from "./platform";
import { InAppRoot } from "./SessionFolderUi";
import { ConfirmSheet } from "./Sheet";
import { sessionFolderLocation } from "./sessionFolders";
import { dayLabel, rowTitle, TrashItemDetails } from "./TrashItemDetails";
import { sessionTrashSubject, subSessionLabel, trashedDescendantCount } from "./sessions/sessionChildGroups";
import {
  DEFAULT_TRASH_RETENTION_DAYS,
  TRASH_BACKUP_NOTICE,
  TRASH_RETENTION_CHOICES,
  type TrashRow,
  type TrashTree,
  emptiableTrash,
  retentionImpact,
  trashDeadline,
} from "./trashModel";
import { openUndoHistory } from "./UndoHistorySheet";
import {
  emptyTrashTree,
  nearestLiveFolder,
  purgeTrashRow,
  restoreTrashRow,
  useTrashFolders,
  useTrashLiveSourceSession,
  useTrashRetention,
} from "./useSessionTrashController";

export { purgeTrashRow, restoreTrashRow, useTrashRetention };

function trashDeleteConfirmationCopy(row: TrashRow, descendants: number): string {
  if (row.kind === "trash-folder") {
    return `The folder, its subfolders and the ${String(row.itemCount)} items inside are deleted now. This cannot be undone.`;
  }
  if (row.kind === "trash-pinned-doc") return "The pinned document and retained snapshots are deleted now. Its source is not deleted. This cannot be undone.";
  if (row.kind === "trash-draft") {
    return "The draft and its recovery history are deleted now. This cannot be undone.";
  }
  return descendants > 0
    ? `The session and its ${subSessionLabel(descendants)} are permanently deleted with their transcripts, worktrees and agent history. This cannot be undone.`
    : "Its transcript, worktree and agent history are deleted now. This cannot be undone.";
}

function TrashItemSheetBody({
  row,
  confirming,
  descendants,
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
  confirming: boolean;
  descendants: number;
  deadline: number | null;
  now: number;
  parentTrashed: boolean;
  alone: string | null;
  liveSourceSession: boolean;
  busy: boolean;
  onOpenSession: () => void;
  onOpenDraft: (() => void) | undefined;
  onOpenPinnedDoc?: (() => void) | undefined;
  onRestoreAsDraft: () => void;
  onConfirmDelete: () => void;
}): React.JSX.Element {
  if (confirming) {
    return (
      <Typography variant="body2" color="text.secondary" sx={{ pb: 1 }}>
        {trashDeleteConfirmationCopy(row, descendants)} {TRASH_BACKUP_NOTICE}
      </Typography>
    );
  }
  return (
    <TrashItemDetails
      row={row}
      deadline={deadline}
      now={now}
      parentTrashed={parentTrashed}
      alone={alone}
      liveSourceSession={liveSourceSession}
      busy={busy}
      onOpenSession={onOpenSession}
      onOpenDraft={onOpenDraft}
      onOpenPinnedDoc={onOpenPinnedDoc}
      onRestoreAsDraft={onRestoreAsDraft}
      onConfirmDelete={onConfirmDelete}
    />
  );
}

function TrashItemSheetActions({
  confirming,
  busy,
  liveSourceSession,
  onClose,
  onCancelConfirm,
  onPurge,
  onRestore,
}: {
  confirming: boolean;
  busy: boolean;
  liveSourceSession: boolean;
  onClose: () => void;
  onCancelConfirm: () => void;
  onPurge: () => void;
  onRestore: () => void;
}): React.JSX.Element {
  if (confirming) {
    return (
      <>
        <Button onClick={onCancelConfirm} color="inherit" disabled={busy}>
          Back
          <Kbd keys="Esc" />
        </Button>
        <Button
          onClick={onPurge}
          color="error"
          variant="contained"
          disabled={busy}
          startIcon={<DeleteForeverOutlined />}
        >
          Delete permanently
          <Kbd keys={`${MOD_LABEL}${ENTER_LABEL}`} />
        </Button>
      </>
    );
  }
  return (
    <>
      <Button onClick={onClose} color="inherit" disabled={busy}>
        Close
        <Kbd keys="Esc" />
      </Button>
      <Button
        onClick={onRestore}
        variant="contained"
        disabled={busy}
        startIcon={<RestoreFromTrashOutlined />}
      >
        {liveSourceSession ? "Restore to session" : "Restore"}
        <Kbd keys={`${MOD_LABEL}${ENTER_LABEL}`} />
      </Button>
    </>
  );
}

export function TrashItemSheet({
  row,
  tree,
  retentionDays,
  now,
  onClose,
  onOpenSession,
  onOpenDraft,
  onOpenPinnedDoc,
}: {
  row: TrashRow;
  tree: TrashTree;
  retentionDays: number;
  now: number;
  onClose: () => void;
  onOpenSession: (id: string) => void;
  onOpenDraft?: ((id: string) => void) | undefined;
  onOpenPinnedDoc?: ((id: string) => void) | undefined;
}): React.JSX.Element {
  const folders = useTrashFolders();
  const liveSourceSession = useTrashLiveSourceSession(row);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const run = (action: () => Promise<void>, done?: () => void): void => {
    setBusy(true);
    void action()
      .then(() => {
        onClose();
        done?.();
      })
      .catch((error: unknown) => {
        documentNotice(error instanceof Error ? error.message : "Could not finish. Try again.");
      })
      .finally(() => setBusy(false));
  };
  const restoreToSession = (): void => {
    if (row.kind !== "trash-draft" || !liveSourceSession) return;
    const trashedAt = row.draft.trashed_at_ms ?? row.trashedAt;
    if (typeof trashedAt !== "number") return;
    run(
      () =>
        restoreSessionDraftFromTrash(
          row.draft.id,
          liveSourceSession.id,
          row.draft.revision,
          trashedAt,
        ),
      () =>
        documentNotice(`Restored "${rowTitle(row)}" to "${liveSourceSession.title || "Session"}"`),
    );
  };
  const restore = (): void =>
    row.kind === "trash-draft" && liveSourceSession
      ? restoreToSession()
      : run(
          () => restoreTrashRow(row, folders),
          () => documentNotice(`Restored "${rowTitle(row)}"`),
        );
  const purge = (): void =>
    run(
      () => purgeTrashRow(row, tree, folders),
      () => documentNotice(`Deleted "${rowTitle(row)}" permanently`),
    );
  useConfirmEnter(!busy, confirming ? purge : restore);
  const deadline = row.trashedAt === null ? null : trashDeadline(row.trashedAt, retentionDays);
  // An item inside a trashed folder restores alone to the nearest live folder.
  const parentTrashed = row.origin === null;
  const alone = parentTrashed
    ? sessionFolderLocation(
        folders,
        nearestLiveFolder(
          folders,
          row.kind === "trash-folder"
            ? row.folder.parent
            : row.kind === "trash-draft"
              ? (row.draft.parent_id ?? null)
              : row.kind === "trash-pinned-doc" ? row.doc.sidebar_folder_id || null
              : (folders.placement[row.session.id] ?? null),
        ),
      )
    : null;
  const descendants = row.kind === "trash-session" ? trashedDescendantCount(row.session, tree.sessions) : 0;
  const subject = row.kind === "trash-session"
    ? sessionTrashSubject(row.session.title, descendants)
    : `"${rowTitle(row)}"`;
  return (
    <InAppRoot>
      <ConfirmSheet
        portal={false}
        open
        onClose={onClose}
        title={confirming ? `Delete ${subject} permanently?` : rowTitle(row)}
        actions={
          <TrashItemSheetActions
            confirming={confirming}
            busy={busy}
            liveSourceSession={Boolean(liveSourceSession)}
            onClose={onClose}
            onCancelConfirm={(): void => setConfirming(false)}
            onPurge={purge}
            onRestore={restore}
          />
        }
      >
        <TrashItemSheetBody
          row={row}
          confirming={confirming}
          descendants={descendants}
          deadline={deadline}
          now={now}
          parentTrashed={parentTrashed}
          alone={alone}
          liveSourceSession={Boolean(liveSourceSession)}
          busy={busy}
          onOpenSession={(): void => {
            if (row.kind === "trash-session")
              run(
                () => restoreTrashRow(row, folders),
                () => onOpenSession(row.session.id),
              );
          }}
          onOpenPinnedDoc={row.kind === "trash-pinned-doc" && onOpenPinnedDoc ? () => { onClose(); onOpenPinnedDoc(row.doc.id); } : undefined}
          onOpenDraft={
            row.kind === "trash-draft" && onOpenDraft
              ? (): void =>
                  run(
                    () => restoreTrashRow(row, folders),
                    () => onOpenDraft(row.draft.id),
                  )
              : undefined
          }
          onRestoreAsDraft={(): void =>
            run(
              () => restoreTrashRow(row, folders),
              () => documentNotice(`Restored "${rowTitle(row)}" as draft`),
            )
          }
          onConfirmDelete={(): void => setConfirming(true)}
        />
      </ConfirmSheet>
    </InAppRoot>
  );
}

function ShorterRetention({
  tree, days, previous, saving, cancel, confirm,
}: {
  tree: TrashTree;
  days: number;
  previous: number;
  saving: boolean;
  cancel: () => void;
  confirm: () => void;
}) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(timer);
  }, []);
  const { due, soon, unknown } = retentionImpact(tree, days, now);
  return (
    <InAppRoot>
      <ConfirmSheet
        portal={false}
        open
        onClose={cancel}
        title={`Shorten Trash retention from ${dayLabel(previous)} to ${dayLabel(days)}?`}
        actions={
          <>
            <Button color="inherit" onClick={cancel}>Cancel</Button>
            <Button
              variant="contained"
              color="error"
              disabled={saving}
              onClick={confirm}
            >
              Keep for {dayLabel(days)}
            </Button>
          </>
        }
      >
        <Stack spacing={1}>
          <Typography variant="body2">
            {due} {due === 1 ? "item" : "items"} could be deleted at the next cleanup
            {" "}and {soon} more {soon === 1 ? "item" : "items"} within the next 7 days.
          </Typography>
          {unknown > 0 && <Typography variant="body2">Missing countdowns for {unknown} more.</Typography>}
          <Typography variant="body2" color="text.secondary">
            This changes the period on every device, including for items already in Trash.
            Kept items are excluded from the estimate. Permanent deletion cannot be undone.
          </Typography>
        </Stack>
      </ConfirmSheet>
    </InAppRoot>
  );
}

/** Trash-wide actions: retention and Empty Trash. */
export function TrashMenuSheet({
  tree: all,
  retention,
  onClose,
}: {
  tree: TrashTree;
  retention: ReturnType<typeof useTrashRetention>;
  onClose: () => void;
}): React.JSX.Element {
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [days, setDays] = useState(retention.days);
  const [shorter, setShorter] = useState<number | null>(null);
  useEffect(() => {
    setDays(retention.days);
    setShorter(null);
  }, [retention.days]);
  // Top-level trashed folders take their subtrees; every trashed session is
  // named so one outside any folder goes too.
  const trashFolders = useTrashFolders();
  const tree = emptiableTrash(all, trashFolders);
  const kept = all.sessions.filter((session) => session.trash_kept).length;
  const rootFolders = tree.folders
    .filter((folder) => !tree.folders.some((other) => other.id === folder.parent))
    .map((folder) => folder.id);
  const empty = (): void => {
    setBusy(true);
    void emptyTrashTree(tree, rootFolders, trashFolders)
      .then(() => {
        onClose();
        documentNotice(kept > 0 ? "Trash emptied, except what is kept" : "Trash emptied");
      })
      .catch((error: unknown) =>
        documentNotice(error instanceof Error ? error.message : "Could not empty Trash."),
      )
      .finally(() => setBusy(false));
  };
  const saveDays = (value: number): void => {
    setDays(value);
    void retention.save(value).catch((error: unknown) => {
      setDays(retention.days);
      documentNotice(error instanceof Error ? error.message : "Could not save the Trash setting.");
    });
  };
  useConfirmEnter(confirming && !busy, empty);
  if (shorter !== null) {
    return (
      <ShorterRetention
        tree={tree}
        days={shorter}
        previous={retention.days}
        saving={retention.saving}
        cancel={() => setShorter(null)}
        confirm={() => {
          setShorter(null);
          saveDays(shorter);
        }}
      />
    );
  }
  const count = tree.sessions.length;
  return (
    <InAppRoot>
      <ConfirmSheet
        portal={false}
        open
        onClose={onClose}
        title={confirming ? "Empty Trash?" : "Trash"}
        actions={
          confirming ? (
            <>
              <Button onClick={(): void => setConfirming(false)} color="inherit" disabled={busy}>
                Back
                <Kbd keys="Esc" />
              </Button>
              <Button
                onClick={empty}
                color="error"
                variant="contained"
                disabled={busy}
                startIcon={<DeleteForeverOutlined />}
              >
                Delete permanently
                <Kbd keys={`${MOD_LABEL}${ENTER_LABEL}`} />
              </Button>
            </>
          ) : (
            <Button onClick={onClose} color="inherit">
              Close
              <Kbd keys="Esc" />
            </Button>
          )
        }
      >
        {confirming ? (
          <Typography variant="body2" color="text.secondary">
            {`${String(count)} sessions, ${String(tree.drafts.length)} drafts, ${String(tree.pinnedDocs?.length ?? 0)} pinned documents and ${String(tree.folders.length)} folders are deleted now. This cannot be undone.`} {TRASH_BACKUP_NOTICE}
            {kept > 0 && ` ${String(kept)} kept sessions and the folders that hold them stay.`}
          </Typography>
        ) : (
          <Stack spacing={2}>
            <TextField
              select
              label="Keep deleted items for"
              value={days}
              disabled={retention.saving}
              onChange={(event): void => {
                const value = Number(event.target.value);
                if (value < retention.days) setShorter(value);
                else saveDays(value);
              }}
              helperText="Applies to everything in Trash, including items already there. Every device and Matrix agents share this setting."
              size="small"
            >
              {[...new Set([...TRASH_RETENTION_CHOICES, retention.days])]
                .sort((a, b) => a - b)
                .map((value) => (
                  <MenuItem key={value} value={value}>
                    {dayLabel(value)}
                    {value === DEFAULT_TRASH_RETENTION_DAYS ? " (default)" : ""}
                  </MenuItem>
                ))}
            </TextField>
            <Button
              color="inherit"
              startIcon={<History />}
              onClick={(): void => {
                onClose();
                openUndoHistory();
              }}
              sx={{ alignSelf: "flex-start" }}
            >
              Undo history
            </Button>
            <Button
              color="error"
              startIcon={<DeleteForeverOutlined />}
              disabled={tree.entries === 0 || busy}
              onClick={(): void => setConfirming(true)}
              sx={{ alignSelf: "flex-start" }}
            >
              Empty Trash…
            </Button>
          </Stack>
        )}
      </ConfirmSheet>
    </InAppRoot>
  );
}
