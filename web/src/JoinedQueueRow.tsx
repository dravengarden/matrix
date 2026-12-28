import {
  ArrowDownward,
  ArrowUpward,
  DeleteOutline,
  EditOutlined,
  EditNoteOutlined,
  SendOutlined,
} from "@mui/icons-material";
import { Box, Button, IconButton, TextField, Tooltip, Typography } from "@mui/material";
import { type ReactNode, useState, useSyncExternalStore } from "react";
import {
  movedOrder,
  openEdit,
  queueEditor,
  type QueueEdit,
  type QueueOffer,
  rowFixed,
  saveOpenEdit,
  setOpenEdit,
  subscribeOpenEdit,
} from "./queueEdit";
import { heldMark, heldReason } from "./service/serviceFunctions";
import { useSessionMeta } from "./service/sessionOffers";
import { useSurfaceProfile } from "./surface/SurfaceProfile";

export function useOpenEdit(session: string) {
  return useSyncExternalStore(subscribeOpenEdit, () => openEdit(session), () => undefined);
}

export function RowAction({
  label,
  held,
  busy = false,
  onClick,
  children,
}: {
  label: string;
  held?: string | undefined;
  busy?: boolean;
  onClick?: () => void;
  children: ReactNode;
}) {
  const desktop = useSurfaceProfile().kind === "desktop";
  const button = (
    <IconButton
      aria-label={label}
      size={desktop ? "small" : "medium"}
      disabled={busy && !held}
      onClick={onClick}
      {...heldMark(held)}
    >
      {children}
    </IconButton>
  );
  return held || busy ? button : <Tooltip title={label}>{button}</Tooltip>;
}

/** Runs one change at a time. After an unclear answer only its receipt is looked up. */
export function useQueueChange(session: string) {
  const run = queueEditor();
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const [lost, setLost] = useState<string>();
  const change = async (next: QueueEdit) => {
    if (!run || busy) return;
    setBusy(true);
    const result = await run(session, next).catch(() => ({ state: "unclear" as const }));
    setBusy(false);
    setLost(result.state === "unclear" && "operation" in result ? result.operation : undefined);
    setNote(
      result.state === "done"
        ? ""
        : ("reason" in result && result.reason) || "Not confirmed. Check before you change it again.",
    );
  };
  const notice = (
    <>
      {note && <Typography variant="caption" role="status" color="text.secondary">{note}</Typography>}
      {lost && <Button size="small" disabled={busy} onClick={() => void change({ kind: "check", operation: lost })}>Check again</Button>}
    </>
  );
  return { change, stuck: busy || lost !== undefined, notice };
}

/** The queue as a whole. Its texts stay below, whatever happens to them. */
export function JoinedQueueHeader({ session }: { session: string }) {
  const row = useSessionMeta(session);
  const { change, stuck, notice } = useQueueChange(session);
  const [asked, setAsked] = useState<readonly string[]>();
  const paused = row?.paused === true;
  const waiting = row?.next_queue?.prompts ?? [];
  const pauseHeld = heldReason("queue.pause", session);
  const clearHeld = heldReason("queue.clear", session) ?? (waiting.length ? undefined : "No message waits here");
  if (asked)
    return (
      <Box role="group" aria-label="Clear queue">
        <Typography variant="caption" component="p">
          Clear all {asked.length} queued messages? Their texts stay readable under Kept messages.
        </Typography>
        <Button size="small" color="error" autoFocus onClick={() => {
          setAsked(undefined);
          void change({ kind: "clear", expected: asked });
        }}>Clear all</Button>
        <Button size="small" color="inherit" onClick={() => setAsked(undefined)}>Cancel</Button>
      </Box>
    );
  return (
    <>
      <Button size="small" color="inherit" data-queue-action="pause" disabled={stuck && !pauseHeld} {...heldMark(pauseHeld)}
        onClick={() => void change({ kind: "pause", paused: !paused })}>{paused ? "Resume" : "Pause"}</Button>
      <Button size="small" color="inherit" data-queue-action="clear" disabled={stuck && !clearHeld} {...heldMark(clearHeld)}
        onClick={() => setAsked(waiting)}>Clear</Button>
      {notice}
    </>
  );
}

/** What can be done with one waiting prompt. */
export function JoinedQueueActions({ session, prompt, text }: {
  session: string;
  prompt: string;
  text: string;
}) {
  const row = useSessionMeta(session);
  const edit = useOpenEdit(session);
  const offer: QueueOffer | undefined = row?.next_queue;
  const { change, stuck, notice } = useQueueChange(session);
  const orderHeld = heldReason("queue.reorder", session, row) ?? rowFixed(offer, prompt, "order");
  const withdrawHeld = heldReason("queue.withdraw", session, row) ?? rowFixed(offer, prompt, "order");
  const editHeld =
    heldReason("queue.edit", session, row) ??
    rowFixed(offer, prompt, "text") ??
    (edit ? "Finish the open edit first" : undefined);
  const move = (step: -1 | 1) => {
    const prompts = offer && movedOrder(offer.prompts, prompt, step);
    if (offer && prompts) void change({ kind: "reorder", expected: offer.prompts, prompts });
  };
  const edge = (step: -1 | 1) => !!offer && movedOrder(offer.prompts, prompt, step) === null;
  return (
    <>
      <Box role="group" aria-label="Message actions" sx={{ display: "flex", flexWrap: "wrap", mx: -0.5 }}>
        <RowAction label="Edit message" held={editHeld} busy={stuck}
          onClick={() => setOpenEdit(session, { prompt, text, busy: false })}><EditOutlined fontSize="small" /></RowAction>
        <RowAction label="Move up" held={orderHeld} busy={stuck || edge(-1)} onClick={() => move(-1)}><ArrowUpward fontSize="small" /></RowAction>
        <RowAction label="Move down" held={orderHeld} busy={stuck || edge(1)} onClick={() => move(1)}><ArrowDownward fontSize="small" /></RowAction>
        <RowAction label="Withdraw message" held={withdrawHeld} busy={stuck}
          onClick={() => void change({ kind: "withdraw", prompt })}><DeleteOutline fontSize="small" /></RowAction>
        <RowAction label="Send now" held={heldReason("queue.sendNow", session) ?? withdrawHeld} busy={stuck}
          onClick={() => void change({ kind: "send_now", prompt })}><SendOutlined fontSize="small" /></RowAction>
        <RowAction label="Move to drafts" held={heldReason("queue.toDraft", session) ?? withdrawHeld ?? rowFixed(offer, prompt, "text")} busy={stuck}
          onClick={() => void change({ kind: "to_draft", prompt })}><EditNoteOutlined fontSize="small" /></RowAction>
      </Box>
      {notice}
    </>
  );
}

/** The text of a waiting prompt or a draft while it is changed. */
export function JoinedQueueEditor({ session, gone = false }: { session: string; gone?: boolean }) {
  const edit = useOpenEdit(session);
  const run = queueEditor();
  if (!edit) return null;
  const { busy, operation } = edit;
  const noun = edit.draft ? "draft" : "message";
  return (
    <Box sx={{ py: 0.5 }}>
      <TextField
        fullWidth
        multiline
        size="small"
        maxRows={6}
        label={gone ? "Unsaved change" : `Edit ${noun}`}
        value={edit.text}
        autoFocus={!gone}
        slotProps={{ htmlInput: { "data-desktop-vim": "off", readOnly: gone || busy || operation !== undefined } }}
        onChange={(event) => setOpenEdit(session, { ...edit, text: event.target.value })}
      />
      <Typography variant="caption" role="status" color="text.secondary" component="p">
        {gone
          ? edit.draft
            ? "This draft was changed, sent or deleted on another device. Copy this text to keep it."
            : "This message left the queue. The conversation shows which text was sent."
          : edit.note}
      </Typography>
      {!gone && (
        <Button size="small" disabled={busy || !edit.text.trim() || !run} onClick={() => run && void saveOpenEdit(session, run)}>
          {operation ? "Check again" : "Save"}
        </Button>
      )}
      <Button size="small" disabled={busy} onClick={() => setOpenEdit(session, undefined)}>
        {gone ? "Discard" : "Cancel"}
      </Button>
    </Box>
  );
}
