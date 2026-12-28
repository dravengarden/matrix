import { JoinedQueueActions, JoinedQueueEditor, JoinedQueueHeader, useOpenEdit } from "./JoinedQueueRow";
import { keptRows } from "./service/savedDrafts";
import { waitingText } from "./service/accountHold";
import { useSessionMeta } from "./service/sessionOffers";
import { Box, Button, Stack, Typography } from "@mui/material";
import { useContext, useEffect, useState } from "react";
import { copyText } from "./clipboard";
import type { QueuedMessage } from "./store/types";
import { useStoreSelector } from "./store";
import { SurfaceContext } from "./surface/SurfaceProfile";

const NONE: readonly QueuedMessage[] = [];
const useQueuedMessages = (session: string): readonly QueuedMessage[] =>
  useStoreSelector((snapshot) => snapshot.queues.get(session)) ?? NONE;

export const delivery = {
  committing: "Saving on this device",
  pending: "Waiting for connection",
  sending: "Waiting for confirmation",
  failed: "Delivery unconfirmed",
};

/** The words of `next/gui/line.ts` for a prompt the service says it never got.
 * Only then does a retry send, once and under the same ID. */
const UPLOAD_FAILED = "Attachment upload not confirmed. Nothing sent. Keep the attachments and try again.";
const NOT_ARRIVED = "Your message did not arrive. Nothing was sent.";

export function promptReason(reason: string | undefined, text: string): string {
  if (reason === "text: Body" && Array.from(text).length > 8192) {
    return "Not sent. Shorten the prompt to 8192 characters or fewer.";
  }
  return reason || "Not confirmed. Check the conversation before sending again.";
}

export function CopyPrompt({ text }: { text: string }) {
  const [result, setResult] = useState<{ text: string; ok: boolean }>();
  useEffect(() => {
    if (!result) return;
    const timer = setTimeout(() => setResult(undefined), 1400);
    return () => clearTimeout(timer);
  }, [result]);
  return (
    <Button size="small" onClick={async () => setResult({ text, ok: await copyText(text) })}>
      {result?.text !== text ? "Copy" : result.ok ? "Copied" : "Copy failed. Try again"}
    </Button>
  );
}

const HOLD = /account is on hold/;

/** Messages the service keeps back, each with its text and why. */
function WaitingMessages({ rows, holds }: { rows: readonly QueuedMessage[]; holds: readonly string[] | undefined }) {
  return (
    <Box aria-label="Waiting messages" role="region" sx={{ flexShrink: 0, maxHeight: "20vh", overflow: "auto", px: 1 }}>
      {rows.map((item) => (
        <Box key={item.id} sx={{ overflowWrap: "anywhere" }}>
          <Typography variant="caption" component="p" color="text.secondary">Waiting: {waitingText(item.waitReason ?? "", holds)}</Typography>
          <Typography variant="body2" sx={{ whiteSpace: "pre-wrap", userSelect: "text" }}>{item.text}</Typography>
        </Box>
      ))}
    </Box>
  );
}

/** Below a prompt in the conversation that was not sent. */
export function UnsentPrompt({ message, retry }: {
  message: Pick<QueuedMessage, "failure" | "text">;
  retry: () => void;
}) {
  // The desktop offers the retry in its own notice.
  const desktop = useContext(SurfaceContext)?.kind === "desktop";
  return (
    <Stack direction="row" spacing={0.5} alignItems="center">
      <Typography variant="caption" color="error">{promptReason(message.failure, message.text)}</Typography>
      <CopyPrompt text={message.text} />
      {!desktop && (message.failure === NOT_ARRIVED || message.failure === UPLOAD_FAILED) && (
        <Button size="small" onClick={retry}>Retry send</Button>
      )}
    </Stack>
  );
}

/** Recovery drafts stay beside the editor on both layouts, even with no panel open.
 * Their local sync status says nothing about delivery of the original prompt. */
export function JoinedQueue({ session, items: rows, retained = false }: {
  session: string;
  items: readonly QueuedMessage[];
  retained?: boolean;
}) {
  const items = retained ? keptRows(session, rows) : rows;
  const open = useOpenEdit(session);
  const edit = open?.draft ? undefined : open;
  const row = useSessionMeta(session);
  const offer = row?.next_queue;
  const waits = edit !== undefined && items.some((item) => item.id === edit.prompt);
  // The always mounted list keeps an edit whose message has left the queue.
  const gone = retained && edit !== undefined && offer?.prompts.includes(edit.prompt) === false;
  // The list of the queue opens with its button. What waits for a person or a
  // release is seen without it.
  const queued = useQueuedMessages(session);
  const stuck = row?.paused ? [] : queued.filter((item) => item.waitReason && (row?.next_again || HOLD.test(item.waitReason)));
  // An empty queue has no list, and a pause must still be seen and ended.
  const idle = retained && row?.paused === true && offer?.prompts.length === 0;
  if (!items.length && !gone && !idle && !(retained && stuck.length)) return null;
  if (!items.length && !gone && !idle) return <WaitingMessages rows={stuck} holds={row?.next_holds} />;
  const title = retained ? "Kept messages" : "Queued messages";
  return (
    <>{retained && stuck.length > 0 && <WaitingMessages rows={stuck} holds={row?.next_holds} />}
    <Box aria-label={title} role="region" sx={{ flexShrink: 0, maxHeight: "20vh", overflow: "auto", px: 1 }}>
      {idle && <Box><Typography variant="caption" color="text.secondary">Queue paused</Typography><JoinedQueueHeader session={session} /></Box>}
      {(items.length > 0 || gone) && <Typography variant="caption" color="text.secondary">{title} ({items.length}){!retained && row?.paused ? " · Queue paused" : ""}</Typography>}
      {!retained && <JoinedQueueHeader session={session} />}
      {gone && <><JoinedQueueEditor session={session} gone /><CopyPrompt text={edit.text} /></>}
      {items.map((item) => (
        <Box key={item.id} sx={{ overflowWrap: "anywhere" }}>
          <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <Typography variant="caption" color={!retained && item.failure ? "error" : "text.secondary"}>
              {retained
                ? promptReason(item.retainedReason, item.text)
                : item.failure || item.waitReason || (item.status ? delivery[item.status] : "Queued")}
            </Typography>
            {retained && <CopyPrompt text={item.text} />}
          </Box>
          {!retained && waits && edit.prompt === item.id
            ? <JoinedQueueEditor session={session} />
            : <Typography variant="body2" sx={{ whiteSpace: "pre-wrap", userSelect: "text" }}>{item.text}</Typography>}
          {!retained && <JoinedQueueActions session={session} prompt={item.id} text={item.text} />}
        </Box>
      ))}
    </Box></>
  );
}
