import {
  DeleteOutline,
  EditOutlined,
  PublishOutlined,
  ReplayOutlined,
  SendOutlined,
} from "@mui/icons-material";
import { Box, Button, Typography } from "@mui/material";
import { useState } from "react";
import { QueuedAttachmentChips } from "./QueuedAttachmentChips";
import { CopyPrompt, delivery } from "./JoinedQueue";
import { JoinedQueueEditor, RowAction, useOpenEdit, useQueueChange } from "./JoinedQueueRow";
import { savedDrafts } from "./service/savedDrafts";
import { setOpenEdit } from "./queueEdit";
import { heldReason } from "./service/serviceFunctions";
import { discardQueued, retryQueued } from "./store";
import type { QueuedMessage } from "./store/types";
import { useSurfaceProfile } from "./surface/SurfaceProfile";
import { outgoingText } from "./store/queueActions";

function DraftRow({ session, row }: { session: string; row: QueuedMessage }) {
  const edit = useOpenEdit(session);
  const { change, stuck, notice } = useQueueChange(session);
  const [asked, setAsked] = useState(false);
  const { cmid, revision, text } = row;
  const draft = revision === undefined ? undefined : { id: row.id, revision };
  const editing = edit?.draft?.id === row.id;
  const send = (front: boolean) =>
    draft && void change({ kind: "send_draft", draft, text: outgoingText(text), ...(front ? { front: true } : {}) });
  const remove = () => {
    setAsked(false);
    if (draft) void change({ kind: "drop_draft", draft });
    else if (cmid !== undefined) void discardQueued(session, cmid);
  };
  return (
    <Box data-desktop-item={row.id} tabIndex={0} sx={{ overflowWrap: "anywhere", py: 0.5 }}>
      {!draft && (
        <Typography variant="caption" color={row.failure ? "error" : "text.secondary"} component="p">
          {row.failure || delivery[row.status ?? "sending"]}
        </Typography>
      )}
      {editing ? (
        <JoinedQueueEditor session={session} />
      ) : (
        <Typography variant="body2" sx={{ whiteSpace: "pre-wrap", userSelect: "text", maxHeight: "8lh", overflow: "auto" }}>{text}</Typography>
      )}
      {row.attachments.length > 0 && <QueuedAttachmentChips attachments={row.attachments} compact />}
      {asked ? (
        <Box role="group" aria-label="Delete draft">
          <Typography variant="caption" component="p">Delete this draft on every device?</Typography>
          <Button size="small" color="error" autoFocus onClick={remove}>Delete</Button>
          <Button size="small" color="inherit" onClick={() => setAsked(false)}>Cancel</Button>
        </Box>
      ) : (
        <Box role="group" aria-label="Draft actions" sx={{ display: "flex", flexWrap: "wrap", alignItems: "center", mx: -0.5 }}>
          {draft ? (
            <>
              <RowAction label="Edit draft" held={edit ? "Finish the open edit first" : undefined} busy={stuck}
                onClick={() => setOpenEdit(session, { prompt: row.id, draft, text, busy: false })}><EditOutlined fontSize="small" /></RowAction>
              <RowAction label="Send draft" busy={stuck || editing} onClick={() => send(false)}><SendOutlined fontSize="small" /></RowAction>
              <RowAction label="Send draft first" held={heldReason("composer.sendFirst", session)} busy={stuck || editing}
                onClick={() => send(true)}><PublishOutlined fontSize="small" /></RowAction>
            </>
          ) : row.status === "failed" && cmid !== undefined && (
            <RowAction label="Save again" onClick={() => retryQueued(session, cmid)}><ReplayOutlined fontSize="small" /></RowAction>
          )}
          {(draft || row.status === "failed") && (
            <RowAction label="Delete draft" busy={stuck || editing} onClick={() => setAsked(true)}><DeleteOutline fontSize="small" /></RowAction>
          )}
          <CopyPrompt text={text} />
        </Box>
      )}
      {notice}
    </Box>
  );
}

/** The drafts of a session of the new Matrix, the same on every device. */
export function JoinedDrafts({ session, items, open = true }: {
  session: string;
  items: readonly QueuedMessage[];
  open?: boolean;
}) {
  const desktop = useSurfaceProfile().kind === "desktop";
  const edit = useOpenEdit(session);
  const rows = savedDrafts(session, items);
  // Another device changed or sent the draft while this one was typing.
  const gone = edit?.draft !== undefined && !edit.busy && edit.operation === undefined &&
    !rows.some((row) => row.id === edit.draft?.id && row.revision === edit.draft.revision);
  if (heldReason("composer.drafts", session) || (!desktop && !rows.length && !gone)) return null;
  return (
    <Box
      aria-label="Drafts"
      role="region"
      hidden={!open}
      {...(desktop ? { "data-desktop-region": "prompt.draft", "data-desktop-focus-default": true, tabIndex: -1 } : {})}
      sx={{ px: 1, overflow: "auto", ...(desktop ? { flex: open ? 1 : undefined, minHeight: 0 } : { flexShrink: 0, maxHeight: "24vh" }) }}
    >
      <Typography variant="caption" color="text.secondary">
        {rows.length || !desktop ? `Drafts (${rows.length})` : "No drafts yet · press ⌘S in Composer to save"}
      </Typography>
      {gone && <><JoinedQueueEditor session={session} gone /><CopyPrompt text={edit.text} /></>}
      {rows.map((row) => <DraftRow key={row.id} session={session} row={row} />)}
    </Box>
  );
}
