import { AccountTree, InfoOutlined, Pause } from "@mui/icons-material";
import { Box, Button, Stack, Typography, useMediaQuery, useTheme } from "@mui/material";
import { useState } from "react";
import { setActiveSessionId } from "../controlPlane";
import { callExecutionParameters, callStateLabel, cancelCall, useManagedCalls } from "../managedCalls";
import { ConfirmSheet, Sheet } from "../Sheet";
import { desktopSize } from "../surface/desktopSize";
import { notify, type QueuedMessage, removeQueued, setPaused, usePausedQueue } from "../useDeliveryAndQueueStore";
import { displayTitle } from "./CallBadges";
import { CallDetailView } from "./CallDetailViews";

const OF_A_CALL = "managed-call:";

/** A message of a call goes only with its call: its runner puts it back. */
function removeWaiting(parent: string, child: string, row: QueuedMessage): Promise<void> {
  return row.cmid?.startsWith(OF_A_CALL)
    ? cancelCall(parent, row.cmid.slice(OF_A_CALL.length))
    : removeQueued(child, row.id);
}

/** A queue may be paused until a person looks at what waits in it. There is no
 * Prompt here to resume it from, so the notice shows both. */
function PausedChildQueue(
  { parent, child, desktop }: { parent: string; child: string; desktop: boolean },
) {
  const [removing, setRemoving] = useState<QueuedMessage | null>(null);
  const { paused, connected, waiting } = usePausedQueue(child);
  if (!paused) return null;
  return (
    <Stack
      data-child-queue-paused
      direction="row"
      spacing={1.5}
      alignItems="center"
      sx={{ mt: 1.5, pt: 1.5, borderTop: 1, borderColor: "divider" }}
    >
      <Pause fontSize="small" sx={{ color: "warning.main" }} />
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Typography variant="body2">
          Queue paused. Messages that wait here are sent when you resume it.
        </Typography>
        {waiting.length > 0 && (
          <Box
            component="ul"
            aria-label="Waiting messages"
            sx={{ m: 0, pl: 2, maxHeight: 160, overflowY: "auto" }}
          >
            {waiting.map((row) => (
              <Box component="li" key={row.id}>
                <Stack direction="row" spacing={1} alignItems="center">
                  <Typography
                    variant="caption"
                    sx={{ flex: 1, minWidth: 0, color: "text.secondary", overflowWrap: "anywhere" }}
                  >
                    {row.text}
                  </Typography>
                  <Button
                    size="small"
                    color="inherit"
                    disabled={!connected}
                    onClick={(): void => setRemoving(row)}
                    sx={{ minHeight: desktop ? desktopSize(26) : 44 }}
                  >
                    Remove
                  </Button>
                </Stack>
              </Box>
            ))}
          </Box>
        )}
      </Box>
      <Button
        size="small"
        variant="outlined"
        color="warning"
        disabled={!connected}
        onClick={(): void => setPaused(child, false)}
        sx={{ minHeight: desktop ? desktopSize(30) : 44 }}
      >
        Resume queue
      </Button>
      <ConfirmSheet
        open={removing !== null}
        onClose={(): void => setRemoving(null)}
        title="Remove this message?"
        confirm={{
          label: "Remove message",
          color: "error",
          disabled: !connected,
          onConfirm: (): void => {
            const row = removing;
            setRemoving(null);
            if (row === null) return;
            void removeWaiting(parent, child, row).catch((error: unknown) =>
              notify(error instanceof Error ? error.message : "The message was not removed.")
            );
          },
        }}
      >
        <Typography variant="body2">
          {removing?.cmid?.startsWith(OF_A_CALL)
            ? "It is not sent, and its call ends without an answer. The queue stays paused."
            : "It is not sent. The queue stays paused."}
        </Typography>
      </ConfirmSheet>
    </Stack>
  );
}

/** Shown instead of the Prompt in a managed child: one controller owns it.
 * Details opens the same call details the parent's Tasks view shows. */
export function ManagedChildNotice(
  { parent, child }: { parent: string; child: string },
): React.JSX.Element {
  const { calls } = useManagedCalls(parent);
  const theme = useTheme();
  const desktop = useMediaQuery(theme.breakpoints.up("md"));
  const [detailsOpen, setDetailsOpen] = useState(false);
  // The newest call that ran this child (a continued child has several).
  const call = calls
    .filter((candidate) => candidate.child_session_id === child)
    .sort((left, right) => right.created_at_ms - left.created_at_ms)[0];
  return (
    <Box
      sx={{
        m: 1,
        p: 1.5,
        border: 1,
        borderColor: "divider",
        borderRadius: 2,
        bgcolor: "background.default",
      }}
    >
      <Stack direction="row" spacing={1.5} alignItems="center">
        <AccountTree fontSize="small" sx={{ color: "text.secondary" }} />
        <Typography variant="body2" sx={{ flex: 1 }}>
          This read-only child conversation is controlled by its parent's
          managed call.
        </Typography>
        {call && (
          <Button
            size="small"
            variant="outlined"
            startIcon={<InfoOutlined fontSize="small" />}
            onClick={(): void => setDetailsOpen(true)}
            sx={{ minHeight: desktop ? desktopSize(30) : 44 }}
          >
            Details
          </Button>
        )}
        <Button
          size="small"
          variant="outlined"
          onClick={(): void => setActiveSessionId(parent)}
          sx={{ minHeight: desktop ? desktopSize(30) : 44 }}
        >
          Open parent
        </Button>
      </Stack>
      <PausedChildQueue parent={parent} child={child} desktop={desktop} />
      {call && (
        <Sheet
          open={detailsOpen}
          onClose={(): void => setDetailsOpen(false)}
          title="Details" islandContext={desktop ? undefined : { title: displayTitle(call), status: callStateLabel(call), facts: callExecutionParameters(call).filter(fact => fact.value !== "Not recorded") }}
          {...(desktop ? { desktopMaxWidth: 560 } : { forceSheet: true })}
          cover
          portal
        >
          <Box sx={{ pb: 2, color: "text.primary", typography: "body2" }}>
            <CallDetailView
              parent={parent}
              call={call}
              desktop={desktop}
            />
          </Box>
        </Sheet>
      )}
    </Box>
  );
}
