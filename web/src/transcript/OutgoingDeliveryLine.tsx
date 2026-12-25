import { HourglassEmpty, Refresh, Undo } from "@mui/icons-material";
import {
  Box,
  Button,
  CircularProgress,
  IconButton,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import { useContext, useState } from "react";
import { useNetworkActionState } from "../NetworkActionFeedback";
import type { OutgoingWaitTone } from "../outgoingDelivery";
import { SessionReloadDialog } from "../SessionReloadDialog";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import { SurfaceContext } from "../surface/SurfaceProfile";
import { useSessionById } from "../useSessionMetaStore";
import type { PendingTranscriptMessage } from "./pendingTranscriptMessage";
import { queuedToDraft } from "./useTranscriptStoreActions";

/**
 * Why an outgoing message has not reached the agent, and what a person can do.
 * @ux-role view
 * @ux-usage Below the outgoing bubble; `onReload` only when nothing but a reload helps.
 * @ux-status stable
 */
export function OutgoingDeliveryLineView({
  label,
  tone,
  desktop,
  cancelling = false,
  onReload,
  onCancel,
}: {
  label: string;
  tone: OutgoingWaitTone;
  desktop: boolean;
  cancelling?: boolean;
  onReload?: (() => void) | undefined;
  onCancel?: (() => void) | undefined;
}): React.JSX.Element {
  const color = tone === "waiting" ? "warning.main" : "text.secondary";
  const target = desktop ? desktopSize(28) : 44;
  return (
    <Stack
      direction="row"
      useFlexGap
      spacing={0.5}
      alignItems="center"
      justifyContent="flex-end"
      sx={{ pr: 0.25, maxWidth: "100%", flexWrap: onReload ? "wrap" : "nowrap" }}
    >
      <Stack
        role="status"
        aria-live="polite"
        direction="row"
        spacing={0.5}
        alignItems="center"
        sx={{ minWidth: 0, "& > svg, & > .MuiCircularProgress-root": { flexShrink: 0 } }}
      >
        {tone !== "progress" ? (
          <HourglassEmpty sx={{ fontSize: glyphSize(13), color }} />
        ) : (
          <CircularProgress size={desktopSize(11)} thickness={5} sx={{ color }} />
        )}
        <Typography variant="caption" sx={{ color, overflowWrap: "anywhere" }}>
          {label}
        </Typography>
      </Stack>
      {onReload && (
        <Button
          size="small"
          color="warning"
          data-desktop-transcript-stop="action"
          startIcon={<Refresh />}
          onClick={onReload}
          sx={{ minHeight: target, flexShrink: 0, textTransform: "none" }}
        >
          Reload session runtime
        </Button>
      )}
      {onCancel && (
        <Tooltip title="Cancel and keep it in Drafts">
          <Box component="span" sx={{ flexShrink: 0 }}>
            <IconButton
              size="small"
              data-desktop-transcript-stop="action"
              aria-label="Cancel and keep it in Drafts"
              aria-busy={cancelling || undefined}
              disabled={cancelling}
              onClick={onCancel}
              sx={{ width: target, height: target }}
            >
              <Undo sx={{ fontSize: glyphSize(18) }} />
            </IconButton>
          </Box>
        </Tooltip>
      )}
    </Stack>
  );
}

// The queue head's only home while the Hub sends it next. Say what delivery waits for
// (Machine, resources, agent start) and, while still queued, can be cancelled
// back to drafts with its text and attachments. Once the Hub took it, only
// its echo is awaited and there is nothing left to cancel. A reload is offered
// only where nothing else helps; a person starts it, through the usual dialog.
export function OutgoingDeliveryLine({
  sessionId,
  queuedId,
  outgoing,
}: {
  sessionId: string;
  queuedId: string;
  outgoing: NonNullable<PendingTranscriptMessage["outgoing"]>;
}): React.JSX.Element {
  const desktop = useContext(SurfaceContext)?.kind === "desktop";
  const cancel = useNetworkActionState();
  const session = useSessionById(sessionId);
  const [reloading, setReloading] = useState(false);
  const canReload =
    outgoing.reload === true &&
    session !== undefined &&
    !session.system &&
    !session.closing &&
    session.trashed_at_ms === undefined;
  return (
    <>
      <OutgoingDeliveryLineView
        label={outgoing.label}
        tone={outgoing.tone}
        desktop={desktop}
        cancelling={cancel.pending}
        onReload={canReload ? (): void => setReloading(true) : undefined}
        onCancel={
          outgoing.departed
            ? undefined
            : (): void => {
                void cancel.run(() => queuedToDraft(sessionId, queuedId));
              }
        }
      />
      {reloading && canReload && (
        <SessionReloadDialog session={session} onClose={(): void => setReloading(false)} />
      )}
    </>
  );
}
