import { uiSize } from "./ui/tokens/designTokens";
import { cssTint, tokenVar, shadeVar } from "./ui/themes/variables";
import { useState } from "react";
import { Alert, Box, Button, CircularProgress, Stack, Typography } from "@mui/material";
import type { Theme } from "@mui/material/styles";

import CallSplitOutlined from "@mui/icons-material/CallSplitOutlined";
import ErrorOutline from "@mui/icons-material/ErrorOutline";
import { prettifyCrashDetail } from "./crashDetail";
import { reloadSession } from "./sessionReload";
import { SessionHandoffCancel } from "./SessionHandoffCancel";
import { useHandoffStatusSlice } from "./useTranscriptAuxStore";
import { glyphSize } from "./surface/desktopSize";
import { bottomEdgeLoadingSx } from "./thoughtSurface";

function locationBadgeSx(theme: Theme): Record<string, unknown> {
  const dark = theme.palette.mode === "dark";
  return {
    display: "inline-flex",
    alignItems: "center",
    px: 0.9,
    py: 0.25,
    borderRadius: 999,
    fontSize: "0.7rem",
    fontWeight: 500,
    lineHeight: 1.2,
    color: "text.secondary",
    bgcolor: cssTint(tokenVar("text.primary"), dark ? 0.075 : 0.055),
    maxWidth: "100%",
    overflow: "hidden",
    textOverflow: "ellipsis",
    whiteSpace: "nowrap",
  };
}

function statusIconBadgeSx(theme: Theme, tone: "accent" | "error"): Record<string, unknown> {
  const dark = theme.palette.mode === "dark";
  const color = tone === "error" ? tokenVar("status.error.solid") : tokenVar("accent.solid");
  return {
    width: uiSize(32),
    height: uiSize(32),
    borderRadius: "10px",
    flexShrink: 0,
    display: "grid",
    placeItems: "center",
    color: tone === "error" ? "error.main" : "primary.main",
    bgcolor: cssTint(color, dark ? 0.16 : 0.1),
  };
}

function stripSurfaceSx(
  theme: Theme,
  tone: "ready" | "preparing" | "blocked",
): Record<string, unknown> {
  const dark = theme.palette.mode === "dark";
  const accent = tone === "blocked" ? tokenVar("status.error.solid") : tokenVar("accent.solid");
  return {
    position: "relative",
    overflow: "hidden",
    mt: 1.25,
    px: 1.5,
    py: 1.25,
    borderRadius: { xs: "14px", sm: "12px" },
    border: "none",
    bgcolor: theme.palette.background.paper,
    backgroundImage:
      tone === "ready"
        ? "none"
        : `linear-gradient(180deg, ${cssTint(accent, dark ? 0.08 : 0.05)} 0%, transparent 100%)`,
    boxShadow:
      tone === "ready"
        ? dark
          ? `0 2px 10px ${cssTint(shadeVar(theme.palette.mode), 0.32)}, inset 0 1px 0 var(--cb-border-specular)`
          : `0 2px 10px ${cssTint(tokenVar("text.primary"), 0.045)}, 0 1px 2px ${cssTint(tokenVar("text.primary"), 0.04)}, inset 0 1px 0 var(--cb-border-specular)`
        : dark
          ? `0 2px 12px ${cssTint(accent, 0.2)}, inset 0 1px 0 var(--cb-border-specular)`
          : `0 2px 10px ${cssTint(accent, 0.1)}, 0 1px 2px ${cssTint(tokenVar("text.primary"), 0.04)}, inset 0 1px 0 var(--cb-border-specular)`,
  };
}

function focusComposer(): void {
  document.querySelector<HTMLElement>(
    "[data-mobile-primary-composer] [data-mobile-editor-area] [contenteditable='true'], " +
      "[data-desktop-region='prompt.composer'] [contenteditable='true']",
  )?.focus();
}

function BlockedStripContent({
  sessionId,
  location,
  detail,
}: {
  sessionId: string;
  location: string;
  detail: string | null;
}): React.JSX.Element {
  const [retrying, setRetrying] = useState(false);
  const [error, setError] = useState("");
  const retry = (): void => {
    setRetrying(true);
    setError("");
    void reloadSession(sessionId)
      .catch((failure: unknown) =>
        setError(failure instanceof Error ? failure.message : "Retry did not start"),
      )
      .finally(() => setRetrying(false));
  };
  return (
    <Stack role="alert" spacing={1} sx={{ flex: 1, minWidth: 0 }}>
      <Stack direction="row" spacing={1.1} alignItems="center" justifyContent="space-between" flexWrap="wrap" useFlexGap>
        <Stack direction="row" spacing={1.1} alignItems="center" sx={{ minWidth: 0, flex: 1 }}>
          <Box aria-hidden sx={(theme) => statusIconBadgeSx(theme, "error")}>
            <ErrorOutline sx={{ fontSize: glyphSize(18) }} />
          </Box>
          <Box sx={{ minWidth: 0 }}>
            <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap>
              <Typography variant="body2" sx={{ fontWeight: 600, lineHeight: 1.3 }}>
                Session didn't start
              </Typography>
              {location && <Box component="span" sx={locationBadgeSx}>{location}</Box>}
            </Stack>
            <Typography variant="caption" color="text.secondary" sx={{ display: "block", mt: 0.2, overflowWrap: "anywhere" }}>
              {detail ? prettifyCrashDetail(detail) : "The agent stopped before its first turn."}
            </Typography>
          </Box>
        </Stack>
        <Button
          data-session-start-retry
          variant="contained"
          size="small"
          disableElevation
          disabled={retrying}
          onClick={retry}
          sx={{ borderRadius: 999, textTransform: "none", px: 1.5, minHeight: 32 }}
        >
          {retrying ? "Retrying…" : "Retry"}
        </Button>
      </Stack>
      {error && <Alert severity="error" sx={{ py: 0.25 }}>{error}</Alert>}
    </Stack>
  );
}

/** Compact in-flow status strip anchored below inherited ancestor history when
 *  a forked or replaced session is preparing, blocked, or awaiting its first
 *  prompt. Replaces the jarring full-page blank spinner with calm continuity. */
export function InlineHandoffStatusStrip({
  sessionId,
  kind,
  location,
  agent,
  sleeping = false,
  crashDetail = null,
}: {
  sessionId: string;
  kind: "preparing" | "blocked" | "ready";
  location: string;
  agent: string;
  sleeping?: boolean | undefined;
  crashDetail?: string | null | undefined;
}): React.JSX.Element {
  const { operation, queuedCount } = useHandoffStatusSlice(sessionId);

  if (kind === "ready") {
    return (
      <Box
        role="region"
        aria-label={`Forked conversation ready for ${agent}`}
        onClick={focusComposer}
        sx={(theme) => {
          const dark = theme.palette.mode === "dark";
          return {
            ...stripSurfaceSx(theme, "ready"),
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 1.25,
            cursor: "text",
            transition: "background-color 180ms ease, border-color 180ms ease, box-shadow 180ms ease",
            "&:hover": {
              borderColor: cssTint(tokenVar("accent.solid"), dark ? 0.34 : 0.24),
              bgcolor: `color-mix(in oklch, ${tokenVar("surface.panel")} ${dark ? 93 : 96}%, ${tokenVar("accent.solid")})`,
            },
          };
        }}
      >
        <Stack direction="row" spacing={1.1} alignItems="center" sx={{ minWidth: 0, flex: 1 }}>
          <Box aria-hidden sx={(theme) => statusIconBadgeSx(theme, "accent")}>
            <CallSplitOutlined sx={{ fontSize: glyphSize(16) }} />
          </Box>
          <Box sx={{ minWidth: 0, flex: 1 }}>
            <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap>
              <Typography variant="body2" sx={{ fontWeight: 600, color: "text.primary", lineHeight: 1.3 }}>
                {agent}
              </Typography>
              {location && <Box component="span" sx={locationBadgeSx}>{location}</Box>}
            </Stack>
            <Typography variant="caption" color="text.secondary" sx={{ display: "block", mt: 0.2 }}>
              {sleeping
                ? "Starts when you send your next message."
                : "Ready on this branch — write a message to continue."}
            </Typography>
          </Box>
        </Stack>
      </Box>
    );
  }

  const isBlocked = kind === "blocked";
  return (
    <Box
      data-handoff-status-strip={kind}
      sx={(theme) => {
        const dark = theme.palette.mode === "dark";
        return {
          ...stripSurfaceSx(theme, isBlocked ? "blocked" : "preparing"),
          ...(!isBlocked && {
            "&::after": bottomEdgeLoadingSx(
              tokenVar("accent.solid"),
              tokenVar("accent.solidHover"),
              dark,
            ),
          }),
        };
      }}
    >
      <Stack
        direction={{ xs: "column", sm: "row" }}
        spacing={1}
        alignItems={{ xs: "stretch", sm: "center" }}
        justifyContent="space-between"
        sx={{ position: "relative", zIndex: 1 }}
      >
        {isBlocked ? (
          <BlockedStripContent sessionId={sessionId} location={location} detail={crashDetail} />
        ) : (
          <Stack role="status" direction="row" spacing={1.15} alignItems="center" sx={{ minWidth: 0, flex: 1 }}>
            <Box aria-hidden sx={(theme) => statusIconBadgeSx(theme, "accent")}>
              <CircularProgress size="0.95rem" thickness={4} sx={{ color: "primary.main" }} />
            </Box>
            <Box sx={{ minWidth: 0, flex: 1 }}>
              <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap>
                <Typography variant="body2" sx={{ fontWeight: 600, color: "text.primary", lineHeight: 1.3 }}>
                  Preparing {agent}
                </Typography>
                {location && <Box component="span" sx={locationBadgeSx}>{location}</Box>}
              </Stack>
              <Typography variant="caption" color="text.secondary" sx={{ display: "block", mt: 0.2 }}>
                {queuedCount > 0
                  ? "Workspace and session are starting — your message will send automatically."
                  : "Creating an isolated workspace and connecting the agent."}
              </Typography>
            </Box>
          </Stack>
        )}
        {operation !== undefined && (
          <Box sx={{ flexShrink: 0, alignSelf: { xs: "flex-end", sm: "center" } }}>
            <SessionHandoffCancel sessionId={sessionId} operation={operation} />
          </Box>
        )}
      </Stack>
    </Box>
  );
}
