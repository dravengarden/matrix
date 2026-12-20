import { Button, Stack } from "@mui/material";
import { DesktopDocReview } from "../docReview";
import { usePinnedReviewActions } from "../../pinnedDocs/usePinnedReviewActions";
import { Action, Notice, Text } from "../../ui";
import { DesktopModal, DesktopModalBody } from "../DesktopModal";
import { ConfirmSheet } from "../../Sheet";
import { useStageFleetSnapshot } from "./stageFleet";
import { useDesktopStage } from "./stageContext";
import { writableSession } from "./stageModel";
import type { ReadingMode } from "../docReview/annotations";

function NotesTargetPicker({ actions }: { actions: ReturnType<typeof usePinnedReviewActions> }) {
  const stage = useDesktopStage();
  const fleet = useStageFleetSnapshot(stage.fleet);
  return (
    <DesktopModal open title="Stage review notes in…" onClose={() => actions.setNotes(null)}>
      <DesktopModalBody>
        <Stack gap={1}>
          <Text tone="muted">
            The notes retain their document ID and originating session. Approval cannot be
            retargeted.
          </Text>
          {[...fleet.values()].filter(writableSession).map((session) => (
            <Button
              key={session.id}
              onClick={() => actions.stageNotes(session.id)}
              sx={{ justifyContent: "flex-start" }}
            >
              {session.title || session.id}
            </Button>
          ))}
        </Stack>
      </DesktopModalBody>
    </DesktopModal>
  );
}

export function StagePinnedDoc({
  id,
  focused,
  mode,
  readingRequest,
  close,
}: {
  id: string;
  focused: boolean;
  mode?: ReadingMode;
  readingRequest?: number;
  close?: () => void;
}) {
  const actions = usePinnedReviewActions(id, close);
  const { doc, props, detail, trashed } = actions;
  if (!doc || !props || !detail)
    return actions.error ? (
      <Notice
        tone="warning"
        action={
          <Stack direction="row" gap={1}>
            <Action onClick={() => void actions.read()}>Retry</Action>
            {close && <Action onClick={close}>Close</Action>}
          </Stack>
        }
      >
        {actions.error}
      </Notice>
    ) : (
      <Text tone="muted">Opening pinned document…</Text>
    );
  // An active pin is the ordinary state and its Unpin action already says so.
  const contextLabel = trashed
    ? "In Trash"
    : doc.status === "active"
      ? undefined
      : "Unpinned review";
  return (
    <Stack
      data-pinned-review-id={id}
      sx={{ flex: 1, minWidth: 0, minHeight: 0, overflow: "hidden" }}
    >
      <DesktopDocReview
        {...props}
        focused={focused}
        pinned={doc.status === "active"}
        {...(contextLabel ? { contextLabel } : {})}
        {...(mode ? { initialReadingMode: mode } : {})}
        {...(readingRequest !== undefined ? { readingRequest } : {})}
        onRefresh={actions.reload}
        {...(doc.session_id && !trashed && detail.state !== "detached"
          ? { onPin: actions.toggle }
          : {})}
        {...(!trashed ? { onPromote: actions.move } : {})}
        {...(actions.origin && !actions.origin.closing
          ? { onOpenSession: actions.openSession, onOpenPath: actions.openPath }
          : {})}
        {...(doc.session_id ? { onQuickApprove: actions.quickApprove } : {})}
        onRemove={() => actions.setConfirmRemove(true)}
        {...(detail.state === "deleted_draft" && !trashed ? { onRestore: actions.restore } : {})}
        onPickNotesTarget={actions.setNotes}
      />
      {actions.notes !== null && <NotesTargetPicker actions={actions} />}
      {actions.confirmRemove && (
        <ConfirmSheet
          open
          title={`Remove "${doc.title}"?`}
          onClose={() => actions.setConfirmRemove(false)}
          actions={
            <>
              <Button onClick={() => actions.setConfirmRemove(false)}>Cancel</Button>
              <Button color="error" disabled={actions.mutating} onClick={actions.remove}>
                Remove pinned document
              </Button>
            </>
          }
        >
          <Text>
            Remove this pin and its retained snapshots. The source file, session or Draft is not
            deleted.
          </Text>
        </ConfirmSheet>
      )}
    </Stack>
  );
}
