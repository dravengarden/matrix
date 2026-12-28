import { JoinedQueueActions, JoinedQueueEditor, useOpenEdit } from "./JoinedQueueRow";
import { serviceMark } from "./service/serviceFunctions";
import { useSessionMeta } from "./service/sessionOffers";
import { Box, Button, Stack, Typography } from "@mui/material";
import { useContext, useEffect, useState } from "react";
import { copyText } from "./clipboard";
import type { QueuedMessage } from "./store/types";
import { SurfaceContext } from "./surface/SurfaceProfile";

const delivery = {
  committing: "Saving on this device",
  pending: "Waiting for connection",
  sending: "Waiting for confirmation",
  failed: "Delivery unconfirmed",
};

/** The words of `next/gui/line.ts` for a prompt the service says it never got.
 * Only then does a retry send, once and under the same ID. */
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
      {!desktop && message.failure === NOT_ARRIVED && (
        <Button size="small" onClick={retry}>Retry send</Button>
      )}
    </Stack>
  );
}

function QueueHeaderActions({ session }: { session: string }) {
  return (
    <>
      <Button size="small" color="inherit" {...serviceMark("queue.pause", session)}>Pause</Button>
      <Button size="small" color="inherit" {...serviceMark("queue.clear", session)}>Clear</Button>
    </>
  );
}

/** Recovery drafts stay beside the editor on both layouts, even with no panel open.
 * Their local sync status says nothing about delivery of the original prompt. */
export function JoinedQueue({ session, items, retained = false }: {
  session: string;
  items: readonly QueuedMessage[];
  retained?: boolean;
}) {
  const edit = useOpenEdit(session);
  const offer = useSessionMeta(session)?.next_queue;
  const waits = edit !== undefined && items.some((item) => item.id === edit.prompt);
  // The always mounted list keeps an edit whose message has left the queue.
  const gone = retained && edit !== undefined && offer?.prompts.includes(edit.prompt) === false;
  if (!items.length && !gone) return null;
  const title = retained ? "Kept messages" : "Queued messages";
  return (
    <Box aria-label={title} role="region" sx={{ flexShrink: 0, maxHeight: "20vh", overflow: "auto", px: 1 }}>
      <Typography variant="caption" color="text.secondary">{title} ({items.length})</Typography>
      {!retained && <QueueHeaderActions session={session} />}
      {gone && <><JoinedQueueEditor session={session} gone /><CopyPrompt text={edit.text} /></>}
      {items.map((item) => (
        <Box key={item.id} sx={{ overflowWrap: "anywhere" }}>
          <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <Typography variant="caption" color={!retained && item.failure ? "error" : "text.secondary"}>
              {retained
                ? promptReason(item.retainedReason, item.text)
                : item.failure || (item.status ? delivery[item.status] : "Queued")}
            </Typography>
            {retained && <CopyPrompt text={item.text} />}
          </Box>
          {!retained && waits && edit.prompt === item.id
            ? <JoinedQueueEditor session={session} />
            : <Typography variant="body2" sx={{ whiteSpace: "pre-wrap", userSelect: "text" }}>{item.text}</Typography>}
          {!retained && <JoinedQueueActions session={session} prompt={item.id} text={item.text} />}
        </Box>
      ))}
    </Box>
  );
}
