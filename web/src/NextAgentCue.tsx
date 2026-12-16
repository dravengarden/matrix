import { Box, Button, Typography } from "@mui/material";
import { useEffect } from "react";
import { expandComposerStackPanel } from "./composerStackAccordion";
import { useNetworkActionState } from "./NetworkActionFeedback";
import { sendStagedQueuePrompt } from "./stagedQueuePrompt";
import { reconcileStagedQueue, useNextAgentQueueState } from "./useDeliveryAndQueueStore";

const buttonSx = { flexShrink: 0, minWidth: 0, textTransform: "none" };

export function NextAgentCue(
  { sessionId, revision, label }: { sessionId: string; revision: number; label: string },
): React.JSX.Element {
  // A previous Send now could have put an optimistic bubble over the queued
  // row. The Controller's queue still owns it until the move is confirmed.
  const { queue, visibleCount } = useNextAgentQueueState(sessionId);
  const move = useNetworkActionState();
  const count = Math.max(queue?.length ?? 0, visibleCount);
  const firstQueued = queue?.[0];
  useEffect(() => {
    if (queue?.length) void reconcileStagedQueue(sessionId, revision).catch(() => undefined);
  }, [queue, sessionId, revision]);
  const trigger = (): Promise<void> | void => {
    if (firstQueued) return sendStagedQueuePrompt(sessionId, revision, firstQueued);
    expandComposerStackPanel("queued");
  };
  const blocker = count > 0 ? `${count} queued · ${label}` : `Starts ${label}`;
  const description = count > 0
    ? `Starts ${label} · ${count} queued will carry over`
    : blocker;
  return (
    <Box sx={{ display: "flex", flex: 1, minWidth: 0, alignItems: "center", gap: 0.5 }}>
      <Typography
        variant="caption"
        noWrap
        color="text.secondary"
        title={description}
        sx={{ flex: 1, minWidth: 0 }}
      >
        {blocker}
      </Typography>
      {(count > 0 || move.pending) && (
        <Button
          size="small"
          color="inherit"
          disabled={move.pending}
          onClick={() => void move.run(trigger)}
          aria-label={firstQueued ? "Send queued message to new agent" : "Review queued messages"}
          sx={buttonSx}
        >
          {move.pending ? "Sending…" : firstQueued ? "Send queued" : "Review queue"}
        </Button>
      )}
    </Box>
  );
}
