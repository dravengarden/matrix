import { cssTint, tokenVar } from "./ui/themes/variables";
import { Button, Stack, Typography } from "@mui/material";

import { useState } from "react";
import { blocksToAttachments } from "./attachments";
import { appendComposerDraft, composerDraftIsEmpty, getDraft, setDraft } from "./draftStore";
import { notifyLineageChanged } from "./ancestorHistory";
import { type CancelledHandoff, cancelHandoff } from "./sessionContext";
import { requestPickSession } from "./sessionPickRequest";

/** The queued first message of a continuation carries its send operation. */
const BOOTSTRAP_PREFIX = "context-";

export function handoffOperation(cmid: string | undefined): string | undefined {
  return cmid?.startsWith(BOOTSTRAP_PREFIX) ? cmid.slice(BOOTSTRAP_PREFIX.length) : undefined;
}

/** Return both the cancelled bootstrap prompt and any unsent local Composer
 *  draft on `destinationSessionId` back to `cancelled.source_session_id`,
 *  clearing the destination draft only after the restore succeeds. */
export function restoreCancelledHandoffDrafts(
  destinationSessionId: string,
  cancelled: Pick<CancelledHandoff, "source_session_id" | "text" | "content">,
): void {
  appendComposerDraft(cancelled.source_session_id, {
    text: cancelled.text,
    attachments: blocksToAttachments(cancelled.content, cancelled.text),
  });
  if (
    destinationSessionId !== cancelled.source_session_id &&
    !composerDraftIsEmpty(destinationSessionId)
  ) {
    const carried = getDraft(destinationSessionId);
    appendComposerDraft(cancelled.source_session_id, {
      text: carried.text,
      attachments: [...carried.attachments],
    });
    setDraft(destinationSessionId, { text: "", attachments: [] });
  }
}

/** While a continuation's first message still waits for its agent, undo the
 *  whole switch: the original comes back with this message in its Composer
 *  and the new session goes to Trash. Once the agent has it, Stop applies. */
export function SessionHandoffCancel(
  { sessionId, operation }: { sessionId: string; operation: string },
): React.JSX.Element {
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const cancel = (): void => {
    setBusy(true);
    setFailure("");
    void cancelHandoff(sessionId, operation)
      .then((cancelled) => {
        restoreCancelledHandoffDrafts(sessionId, cancelled);
        notifyLineageChanged(sessionId);
        requestPickSession(cancelled.source_session_id, cancelled.session ?? undefined);
      })
      .catch((error: unknown) =>
        setFailure(error instanceof Error ? error.message : "Could not cancel")
      )
      .finally(() => setBusy(false));
  };
  return (
    <Stack direction="row" spacing={1} alignItems="center" sx={{ minWidth: 0 }}>
      {failure && (
        <Typography variant="caption" color="error" sx={{ minWidth: 0 }}>
          {failure}
        </Typography>
      )}
      <Button
        data-handoff-cancel
        size="small"
        disabled={busy}
        title="Go back to the original session with this message"
        onClick={cancel}
        sx={(theme) => ({
          flexShrink: 0,
          minWidth: "auto",
          height: 30,
          minHeight: 30,
          "@media (pointer: coarse)": { minHeight: 30 },
          py: 0,
          px: 1.4,
          borderRadius: 999,
          border: "none",
          fontSize: "0.75rem",
          fontWeight: 600,
          lineHeight: 1,
          whiteSpace: "nowrap",
          textTransform: "none",
          color: "text.secondary",
          bgcolor: cssTint(tokenVar("text.primary"), theme.palette.mode === "dark" ? 0.08 : 0.06),
          "&:hover": {
            color: "text.primary",
            bgcolor: cssTint(tokenVar("text.primary"), theme.palette.mode === "dark" ? 0.14 : 0.1),
          },
        })}
      >
        {busy ? "Cancelling…" : "Cancel switch"}
      </Button>
    </Stack>
  );
}
