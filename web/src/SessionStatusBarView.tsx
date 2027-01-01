import { cssTint, tokenVar } from "./ui/themes/variables";
import { Bedtime, ErrorOutline, Refresh, WarningAmberRounded } from "@mui/icons-material";
import { Box, Button, Stack, Typography } from "@mui/material";

import { type ReactNode } from "react";
import { prettifyCrashDetail } from "./crashDetail";
import type { SessionMeta, Status } from "./protocol";
import { ErrorDetails } from "./TranscriptItems";
import { isRecoverableLiveTurnFailure, isRefusedInput, REFUSED_INPUT_HINT } from "./turnRecovery";
import { HintTooltip } from "./HintTooltip";
import { Text, UI_ICON, UI_RADIUS, uiSize, useUiTokens } from "./ui";

export interface SessionStatusBarViewProps {
  status: Status;
  /** The Desktop reader supplies its own quiet Asleep indicator. */
  desktop?: boolean;
  /** The last start left no worker, or nobody knows yet. */
  start?: SessionMeta["next_start"];
  /** Messages wait in the queue. After an interruption none is sent by itself. */
  queued?: boolean;
  crashDetail: string | null;
  crashKey: string | null;
  recoverableLiveWorker?: boolean;
  recoveryEnabled?: boolean;
  continuing?: boolean;
  onContinue?: () => void;
  onReload?: (() => void) | undefined;
  putBackAction?: ReactNode;
}

/** Pure presentational status banner for interrupted, crashed, and asleep sessions. */
export function SessionStatusBarView({
  status,
  desktop = false,
  start,
  queued = false,
  crashDetail,
  crashKey,
  recoverableLiveWorker = false,
  recoveryEnabled = true,
  continuing = false,
  onContinue,
  onReload,
  putBackAction,
}: SessionStatusBarViewProps): React.JSX.Element | null {
  const recoverableLiveTurn =
    status === "crashed" && recoverableLiveWorker && isRecoverableLiveTurnFailure(crashDetail);
  const canReloadCrash =
    status === "crashed" &&
    recoveryEnabled &&
    onReload !== undefined &&
    !isRefusedInput(crashDetail) &&
    !recoverableLiveTurn;
  let tone: "warning" | "error" | "neutral";
  let icon: React.JSX.Element;
  let text: string;
  if (status === "interrupted") {
    tone = "warning";
    icon = <WarningAmberRounded fontSize="small" />;
    text = queued
      ? "Last turn was interrupted before it finished — the queued messages wait. Press Send now on one of them to go on."
      : "Last turn was interrupted before it finished — send a message to start a new one.";
  } else if (status === "crashed") {
    tone = "error";
    icon = <ErrorOutline fontSize="small" />;
    text = crashDetail
      ? prettifyCrashDetail(crashDetail)
      : start === "checking"
      ? "Checking whether the session started. If this takes more than a minute, reload."
      : start === "failed"
      ? "The session did not start — reload or send a message to start it."
      : canReloadCrash
        ? "Agent stopped unexpectedly — reload or send a message to restart it."
        : "Agent stopped unexpectedly — send a message to restart it.";
  } else if (status === "exited") {
    if (desktop) return null;
    tone = "neutral";
    icon = <Bedtime fontSize="small" />;
    text = "Asleep · Settings stay available. Sending wakes the agent.";
  } else {
    return null; // running / busy / starting → live
  }
  return (
    <Stack
      role="status"
      data-desktop-session-status-bar={desktop ? status : undefined}
      direction="row"
      spacing={1}
      alignItems="center"
      sx={(theme) => {
        const main =
          tone === "error"
            ? tokenVar("status.error.solid")
            : tone === "warning"
              ? tokenVar("status.warning.solid")
              : tokenVar("text.muted");
        return {
          flexShrink: 0,
          px: 1.5,
          py: 0.75,
          borderTop: 1,
          borderColor: cssTint(main, 0.4),
          bgcolor: cssTint(main, tone === "neutral" ? 0.08 : 0.14),
          color: tone === "neutral" ? theme.palette.text.secondary : main,
        };
      }}
    >
      <Box sx={{ display: "flex", flexShrink: 0 }}>{icon}</Box>
      <Box sx={{ minWidth: 0, flex: 1 }}>
        <Typography variant="caption" sx={{ fontWeight: 600, lineHeight: 1.3 }}>
          {text}
        </Typography>
        {status === "crashed" && crashKey !== null && isRefusedInput(crashDetail) && (
          <Stack direction="row" spacing={0.75} alignItems="center" sx={{ flexWrap: "wrap" }}>
            <Typography variant="caption" component="div" sx={{ lineHeight: 1.3 }}>
              {REFUSED_INPUT_HINT}
            </Typography>
            {putBackAction}
          </Stack>
        )}
        {recoverableLiveTurn && (
          <Stack
            direction="row"
            spacing={0.75}
            alignItems="center"
            sx={{ mt: 0.25, flexWrap: "wrap" }}
          >
            <Typography variant="caption" component="div" sx={{ lineHeight: 1.3 }}>
              The session is still open where it stopped.
            </Typography>
            {recoveryEnabled && onContinue && (
              <Button
                size="small"
                variant="outlined"
                color="inherit"
                disabled={continuing}
                data-turn-failure-continue
                data-desktop-transcript-stop="action"
                onClick={onContinue}
                sx={{ minHeight: 28, py: 0.1, px: 1, flexShrink: 0, textTransform: "none" }}
              >
                {continuing ? "Continuing…" : "Continue"}
              </Button>
            )}
          </Stack>
        )}
        {status === "crashed" && crashDetail && crashDetail !== text && (
          <ErrorDetails detail={crashDetail} />
        )}
      </Box>
      {canReloadCrash && (
        <Button
          size="small"
          variant="outlined"
          color="inherit"
          startIcon={<Refresh fontSize="small" />}
          data-session-crash-reload
          data-desktop-transcript-stop="action"
          onClick={onReload}
          sx={{
            minHeight: desktop ? 28 : 34,
            py: 0.1,
            px: 1,
            flexShrink: 0,
            textTransform: "none",
          }}
        >
          Reload
        </Button>
      )}
    </Stack>
  );
}

/** Out-of-flow reader chrome: sleeping does not resize the conversation. */
export function DesktopAsleepIndicator() {
  const tokens = useUiTokens();
  return (
    <HintTooltip title="Settings stay available. Sending wakes the agent.">
      <Box
        data-desktop-asleep-indicator=""
        role="status"
        sx={{
          position: "absolute",
          top: uiSize(4),
          right: uiSize(12),
          zIndex: 4,
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(4),
          px: uiSize(5),
          height: uiSize(16),
          color: tokens.text.muted,
          bgcolor: tokens.surface.subtle,
          borderRadius: `${UI_RADIUS.control}px`,
        }}
      >
        <Bedtime sx={{ fontSize: UI_ICON.xs }} />
        <Text role="micro" tone="muted">
          Asleep
        </Text>
      </Box>
    </HintTooltip>
  );
}
