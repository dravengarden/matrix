import { AccountTree, InfoOutlined, Pause } from "@mui/icons-material";
import { Box, Button, Stack, Typography, useMediaQuery, useTheme } from "@mui/material";
import { useState } from "react";
import { setActiveSessionId } from "../controlPlane";
import { callExecutionParameters, callStateLabel, useManagedCalls } from "../managedCalls";
import { Sheet } from "../Sheet";
import { desktopSize } from "../surface/desktopSize";
import { setPaused, usePausedQueue } from "../useDeliveryAndQueueStore";
import { displayTitle } from "./CallBadges";
import { CallDetailView } from "./CallDetailViews";

/** A queue may be paused until a person looks at what waits in it. There is no
 * Prompt here to resume it from, so the notice shows both. */
function PausedChildQueue({ child, desktop }: { child: string; desktop: boolean }) {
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
            sx={{ m: 0, pl: 2, maxHeight: 96, overflowY: "auto" }}
          >
            {waiting.map((row) => (
              <Typography
                key={row.id}
                component="li"
                variant="caption"
                sx={{ color: "text.secondary", overflowWrap: "anywhere" }}
              >
                {row.text}
              </Typography>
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
      <PausedChildQueue child={child} desktop={desktop} />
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
