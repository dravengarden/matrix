import { SendingLabel } from "./SendingLabel";
import { cssTint, tokenVar } from "../ui/themes/variables";
import { Close, CloudUpload, ErrorOutline, Refresh, Undo } from "@mui/icons-material";
import {
  Box,
  CircularProgress,
  IconButton,
  keyframes,
  Paper,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import { attachmentTrayForSurface } from "../composer/attachmentPresentation";
import { haptic, importantHaptic } from "../haptic";
import {
  canReturnFromPendingRow,
  homeForOrigin,
  pendingSyncAppearance,
  returnLabelForHome,
} from "../localFirstDelivery";
import { MessagePreview } from "../MessagePreview";
import { mobilePendingRowMinHeight } from "../mobileComposerPrimitives";
import { QueuedAttachmentChips } from "../QueuedAttachmentChips";
import { fireLabel } from "../scheduleTime";
import type { QueuedMessage } from "../store/types";
import { desktopSize, glyphSize } from "../surface/desktopSize";

export const uploadPulse = keyframes`
  0%, 100% { opacity: 0.42; transform: translateY(0); }
  50% { opacity: 1; transform: translateY(-1px); }
`;

/** Optimistic draft/queue row shown immediately before the service confirms. */
export function OptimisticDraftRowView({
  sessionId,
  kind,
  message,
  connected = true,
  onRetry,
  onReturnFailed,
  onDiscard,
}: {
  sessionId: string;
  kind: "queued" | "draft";
  message: QueuedMessage;
  connected?: boolean;
  onRetry?: ((sessionId: string, cmid: string) => void) | undefined;
  onReturnFailed?: ((sessionId: string, cmid: string) => void) | undefined;
  onDiscard?: ((sessionId: string, cmid: string) => void) | undefined;
}): React.JSX.Element {
  const appearance = pendingSyncAppearance(message.status, connected);
  const failed = appearance === "failed";
  const saving = appearance === "saving";
  const sending = appearance === "sending";
  const syncing = appearance === "syncing";
  const cmid = message.cmid ?? "";
  const previewText = message.text;
  const previewTray = attachmentTrayForSurface(message.attachments, previewText);
  const canReturn = failed && !message.schedule && canReturnFromPendingRow(kind, message.origin);
  const returnHome = homeForOrigin(message.origin ?? (kind === "queued" ? "draft" : "composer"));
  return (
    <Paper
      elevation={0}
      sx={{
        p: 0.75,
        display: "flex",
        alignItems: "flex-start",
        minHeight: mobilePendingRowMinHeight,
        gap: 0.5,
        bgcolor: failed
          ? cssTint(tokenVar("status.error.solid"), 0.06)
          : saving || sending
            ? cssTint(tokenVar("accent.solid"), 0.05)
            : syncing
              ? cssTint(tokenVar("accent.solid"), 0.06)
              : "background.paper",
        border: "1px solid",
        borderColor: failed ? tokenVar("status.error.border") : "transparent",
      }}
    >
      {failed && (
        <ErrorOutline
          aria-label="Failed"
          sx={{ color: "error.main", fontSize: glyphSize(16), flexShrink: 0 }}
        />
      )}
      {(saving || sending) && (
        <CircularProgress
          size={desktopSize(13)}
          thickness={5}
          sx={{ color: "primary.main", mt: 0.25, flexShrink: 0 }}
        />
      )}
      {syncing && (
        <CloudUpload
          aria-hidden
          sx={{
            fontSize: glyphSize(16),
            color: tokenVar("accent.fg"),
            mt: 0.25,
            flexShrink: 0,
            animation: `${uploadPulse} 1.4s ease-in-out infinite`,
            "@media (prefers-reduced-motion: reduce)": { animation: "none" },
          }}
        />
      )}
      <Box sx={{ flex: 1, minWidth: 0 }}>
        {previewText.trim() !== "" ? (
          <MessagePreview text={previewText} attachments={message.attachments} />
        ) : previewTray.length === 0 ? (
          <Typography variant="body2" sx={{ color: "text.secondary" }}>
            📎 attachment
          </Typography>
        ) : null}
        {syncing && (
          <Typography variant="caption" sx={{ color: tokenVar("accent.fg") }}>
            {connected ? "Waiting for Matrix…" : "Waiting for connection…"}
          </Typography>
        )}
        {(saving || sending) && (
          <Typography variant="caption" sx={{ color: "text.secondary" }}>
            {kind === "draft" || saving ? "Saving…" : <SendingLabel session={sessionId} operation={message.cmid} />}
          </Typography>
        )}
        {failed && (
          <Typography variant="caption" sx={{ color: "error.main" }}>
            {message.failure ?? "Couldn't reach Matrix"}
          </Typography>
        )}
        {message.schedule && (
          <Typography variant="caption" color="text.secondary">
            Scheduled · {fireLabel(message.schedule.fire_at_ms)}
          </Typography>
        )}
        {previewTray.length > 0 && <QueuedAttachmentChips attachments={previewTray} />}
      </Box>
      {failed && (
        <OptimisticFailedActions
          sessionId={sessionId}
          cmid={cmid}
          canRetry={!message.schedule}
          canReturn={canReturn}
          returnLabel={returnLabelForHome(returnHome)}
          onRetry={onRetry}
          onReturnFailed={onReturnFailed}
          onDiscard={onDiscard}
        />
      )}
    </Paper>
  );
}

function OptimisticFailedActions({
  sessionId,
  cmid,
  canRetry,
  canReturn,
  returnLabel,
  onRetry,
  onReturnFailed,
  onDiscard,
}: {
  sessionId: string;
  cmid: string;
  canRetry: boolean;
  canReturn: boolean;
  returnLabel: string;
  onRetry?: ((sessionId: string, cmid: string) => void) | undefined;
  onReturnFailed?: ((sessionId: string, cmid: string) => void) | undefined;
  onDiscard?: ((sessionId: string, cmid: string) => void) | undefined;
}): React.JSX.Element {
  return (
    <Stack direction="row" sx={{ flexShrink: 0 }}>
      {canRetry && (
        <Tooltip title="Retry">
          <IconButton
            size="small"
            aria-label="retry send"
            onClick={(): void => {
              haptic();
              onRetry?.(sessionId, cmid);
            }}
          >
            <Refresh fontSize="small" />
          </IconButton>
        </Tooltip>
      )}
      {canReturn && (
        <Tooltip title={returnLabel}>
          <IconButton
            size="small"
            aria-label={returnLabel}
            onClick={(): void => {
              haptic();
              onReturnFailed?.(sessionId, cmid);
            }}
          >
            <Undo fontSize="small" />
          </IconButton>
        </Tooltip>
      )}
      <Tooltip title="Discard">
        <IconButton
          size="small"
          aria-label="discard"
          onClick={(): void => {
            importantHaptic();
            onDiscard?.(sessionId, cmid);
          }}
        >
          <Close fontSize="small" />
        </IconButton>
      </Tooltip>
    </Stack>
  );
}
