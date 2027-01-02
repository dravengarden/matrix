import { useEffect, useState } from "react";
import { Box, CircularProgress, Tooltip } from "@mui/material";
import type { SxProps, Theme } from "@mui/material";
import { Circle, ErrorOutline, Schedule } from "@mui/icons-material";
import type { ProviderUpdate, SessionAwaiting, Status } from "./protocol";
import { type ResourceWaitAction, type ResourceWaitKind, resourceWaitLabel } from "./resourceWait";
import {
  backgroundProviderUpdateLabel,
  backgroundTasksLabel,
  providerUpdateProgress,
  waitingBackgroundTasks,
  waitingOnBackground,
} from "./backgroundActivity";
import { LoadingMark } from "./ui";
import { LayerTTooltip } from "./ui/tooltip/LayerTTooltip";
import { tokenVar } from "./ui/themes/variables";
import { UI_ICON } from "./ui/tokens/designTokens";
import { glyphSize } from "./surface/desktopSize";

// Activity rings draw at the settled dot's visual weight, not the full 1rem
// slot: a 16px ring towers over the 10px dot and the adjacent Provider logo.
// Touch centers them in the settled dot's 1rem slot so titles stay put; a margin
// would not do, since a Stack resets its children's.
const RING_PX = 11;
const ringSize = glyphSize(RING_PX);
const ringSlot = {
  display: "inline-flex",
  justifyContent: "center",
  width: "1rem",
  flexShrink: 0,
} as const;

// Status is shown as a single color-coded activity mark (no text label), so the
// hue has to carry the whole meaning. The palette tokens are chosen so the
// colors read the same here and in any future status surface:
//   green (success)       — live:     running (idle, ready).
//   theme (primary)      — busy:     a turn in flight, shown as a MUI ring.
//   theme (primary)      — starting:  process spinning up, not ready yet (three bars).
//   grey  (text.disabled) — dormant:   exited cleanly + resumable — "asleep, wakes
//                                       on resume". Deliberately NOT a warning hue.
//   amber (warning)       — interrupted: a turn was cut off by a daemon restart —
//                                       unfinished, needs attention. Amber (not the
//                                       crashed red) reads as "incomplete", not "dead".
//   red   (error)         — crashed:   died abnormally, can't reply.
export function statusColor(s: Status): string {
  switch (s) {
    case "running":
      return "success.main";
    case "busy":
      return "primary.main";
    case "starting":
      return "primary.main";
    case "exited":
      return "text.disabled";
    case "interrupted":
      return "warning.main";
    case "crashed":
      return "error.main";
  }
}

// Human-readable meaning for the dot — surfaced in its tooltip / aria-label,
// since the dot itself is just color. Mirrors the statusColor mapping above.
export function statusLabel(s: Status): string {
  switch (s) {
    case "running":
      return "Live";
    case "busy":
      return "Running…";
    case "starting":
      return "Starting…";
    case "exited":
      return "Dormant";
    case "interrupted":
      return "Interrupted";
    case "crashed":
      return "Crashed";
  }
}

function delegatedLabel(awaiting: SessionAwaiting | undefined): string {
  return awaiting?.needs_owner ? "Delegated tasks need you" : "Waiting for delegated tasks";
}

export const STARTUP_FAILURE_LABEL = "Failed to start before first turn";

/** A failed launch is inspectable history, not a pending owner action. */
export function StartupFailureGlyph({ desktop = false }: { desktop?: boolean }) {
  const TooltipSlot = desktop ? LayerTTooltip : Tooltip;
  return (
    <TooltipSlot title={STARTUP_FAILURE_LABEL} enterDelay={300}>
      <ErrorOutline
        titleAccess={STARTUP_FAILURE_LABEL}
        data-session-startup-failed="true"
        sx={{
          fontSize: desktop ? UI_ICON.sm : "0.95rem",
          flexShrink: 0,
          color: tokenVar("text.muted"),
        }}
      />
    </TooltipSlot>
  );
}

// One status indicator, shared by the header and the sidebar list so the
// "green = ready, theme = working, grey = dormant" code reads identically everywhere. The
// dot encodes state by color; the tooltip + aria-label spell it out for hover and
// assistive tech (touch has no hover, but the wording is also redundant with
// the surrounding chrome).
export function StatusDot({
  status,
  startupFailed,
  awaiting,
  backgroundTasks,
  passiveBackgroundTasks,
  providerUpdate,
  resourceWait,
  resourceWaitKind,
  resourceWaitAction,
  sx,
  desktop = false,
  lastKnown = false,
}: {
  desktop?: boolean;
  /** This device has no live line: work is what it was at the last contact. */
  lastKnown?: boolean | undefined;
  status: Status;
  startupFailed?: boolean | undefined;
  awaiting?: SessionAwaiting | undefined;
  backgroundTasks?: number | undefined;
  passiveBackgroundTasks?: number | undefined;
  providerUpdate?: ProviderUpdate | undefined;
  resourceWait?: string | undefined;
  resourceWaitKind?: ResourceWaitKind | undefined;
  resourceWaitAction?: ResourceWaitAction | undefined;
  sx?: SxProps<Theme>;
}): React.JSX.Element {
  if (startupFailed) return <StartupFailureGlyph desktop={desktop} />;
  const TooltipSlot = desktop ? LayerTTooltip : Tooltip;
  const extra = Array.isArray(sx) ? sx : sx ? [sx] : [];
  const delegated =
    (status === "running" || status === "exited") && (awaiting?.delegations ?? 0) > 0;
  // A start that waits for a person is not progress.
  const starting = status === "starting" && !resourceWaitAction;
  if (!delegated && resourceWait && status !== "busy" && !starting) {
    const label = resourceWaitLabel({
      resource_wait: resourceWait,
      ...(resourceWaitKind ? { resource_wait_kind: resourceWaitKind } : {}),
      ...(resourceWaitAction ? { resource_wait_action: resourceWaitAction } : {}),
    });
    const quiet = resourceWaitKind === "start_turn";
    return (
      <TooltipSlot title={label}>
        <Schedule
          aria-label={label}
          sx={[
            {
              fontSize: desktop ? UI_ICON.sm : glyphSize(12),
              // The settled dot's slot, so the title stays put when a wait begins.
              width: desktop ? UI_ICON.sm : "1rem",
              flexShrink: 0,
              color: tokenVar(quiet ? "text.secondary" : "status.warning.fg"),
            },
            ...extra,
          ]}
        />
      </TooltipSlot>
    );
  }
  // "busy" and "starting" are the *active* states — a turn is in flight, or the
  // process is spinning up — so a static dot would read as idle/stuck. Render the
  // active states with a MUI ring for work, or three bars for startup, following
  // statusColor for palette continuity. running / exited / crashed are settled,
  // so they stay a color-coded dot. `color="inherit"` lets the sx `color`
  // (statusColor) drive the mark instead of a fixed MUI palette slot.
  // An idle session whose agent still waits on its own background work is
  // not settled either: it resumes on that work's result without a prompt.
  const waitingCount = waitingBackgroundTasks(backgroundTasks, passiveBackgroundTasks);
  const waiting = waitingOnBackground(status, backgroundTasks, passiveBackgroundTasks);
  // An unattended Provider update is starting without anyone waiting on it;
  // it fills a determinate ring instead of spinning like a cold start.
  const updating = backgroundProviderUpdateLabel(status, providerUpdate);
  if (!delegated && updating && providerUpdate) {
    return (
      <ProviderUpdateRing
        label={updating}
        startedAtMs={providerUpdate.started_at_ms}
        sx={sx}
        desktop={desktop}
      />
    );
  }
  const shown: Status = delegated || waiting ? "busy" : status;
  const active = shown === "busy" || shown === "starting";
  const meaning = delegated ? delegatedLabel(awaiting) : waiting ? backgroundTasksLabel(waitingCount) : statusLabel(status);
  const label = active && lastKnown ? `${meaning.replace(/…$/, "")} at the last contact` : meaning;
  const indicator =
    active && desktop ? (
      <Box
        component="span"
        data-session-activity={shown === "busy" ? "true" : undefined}
        data-session-starting={shown === "starting" ? "true" : undefined}
        sx={[{ display: "inline-flex", flexShrink: 0 }, ...extra]}
      >
        <LoadingMark
          size="sm"
          tone={
            delegated && awaiting?.needs_owner
              ? "warning"
              : "accent"
          }
          label={label}
          still={lastKnown}
        />
      </Box>
    ) : active ? (
      <CircularProgress
        data-session-activity={shown === "busy" ? "true" : undefined}
        data-session-starting={shown === "starting" ? "true" : undefined}
        size={ringSize}
        thickness={6}
        disableShrink
        color="inherit"
        aria-label={label}
        sx={{
          flexShrink: 0,
          color: delegated && awaiting?.needs_owner ? "warning.main" : statusColor(shown),
          ...(lastKnown ? { "&, & *": { animation: "none !important" } } : {}),
        }}
      />
    ) : (
      <Circle
        aria-label={label}
        sx={[
          {
            fontSize: "0.625rem",
            // Reserve the same inline slot as the activity glyph so titles
            // remain aligned when a session starts or finishes work.
            width: desktop ? UI_ICON.sm : "1rem",
            flexShrink: 0,
            color: statusColor(shown),
          },
          ...extra,
        ]}
      />
    );
  const mark = (
    <TooltipSlot title={label} enterDelay={300}>
      {indicator}
    </TooltipSlot>
  );
  // The tooltip labels its child, so the slot stays outside it: the ring alone
  // carries the status name.
  return active && !desktop
    ? <Box component="span" sx={[ringSlot, ...extra]}>{mark}</Box>
    : mark;
}

// Determinate twin of the startup spinner: same size and accent, a faint
// full track, and an estimated fill that advances once a second.
function ProviderUpdateRing({
  label,
  startedAtMs,
  sx,
  desktop,
}: {
  label: string;
  startedAtMs: number;
  desktop: boolean;
  sx?: SxProps<Theme> | undefined;
}): React.JSX.Element {
  const TooltipSlot = desktop ? LayerTTooltip : Tooltip;
  const extra = Array.isArray(sx) ? sx : sx ? [sx] : [];
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1_000);
    return () => clearInterval(timer);
  }, []);
  const progress = providerUpdateProgress(startedAtMs, now);
  const size = desktop ? UI_ICON.sm : ringSize;
  return (
    <TooltipSlot title={`${label} (~${String(progress)}%)`} enterDelay={300}>
      <Box
        role="progressbar"
        aria-label={label}
        aria-valuenow={progress}
        aria-valuemin={0}
        aria-valuemax={100}
        sx={[
          {
            position: "relative",
            display: "inline-flex",
            flexShrink: 0,
            width: desktop ? size : "1rem",
            height: size,
            justifyContent: "center",
            color: statusColor("starting"),
          },
          ...extra,
        ]}
      >
        <CircularProgress
          variant="determinate"
          value={100}
          size={size}
          thickness={6}
          color="inherit"
          aria-hidden
          sx={{ position: "absolute", opacity: 0.25 }}
        />
        <CircularProgress
          variant="determinate"
          value={progress}
          size={size}
          thickness={6}
          color="inherit"
          aria-hidden
          sx={{ position: "absolute" }}
        />
      </Box>
    </TooltipSlot>
  );
}
