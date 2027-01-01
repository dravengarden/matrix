import { cssTint, tokenVar } from "./ui/themes/variables";
import { UI_MOTION, uiSize } from "./ui/tokens/designTokens";
import { Box, CircularProgress } from "@mui/material";
import { type Theme } from "@mui/material/styles";
import { CheckCircleOutline, ErrorRounded, WarningRounded } from "@mui/icons-material";

/** Shared trailing cluster geometry, independent of the text baseline. */
export const TOOL_TRAILING_SX = {
  display: "inline-flex",
  alignItems: "center",
  alignSelf: "center",
  gap: 0.625,
  flexShrink: 0,
} as const;

export const TOOL_STATUS_SLOT_SX = {
  width: "1.05em",
  height: "1.05em",
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  alignSelf: "center",
  flexShrink: 0,
  transition: `color ${UI_MOTION.instant}`,
  "@media (prefers-reduced-motion: reduce)": { transition: "none" },
} as const;

export const TOOL_STATUS_ICON_SX = {
  fontSize: "0.95em",
  flexShrink: 0,
  // SVG glyphs can retain their authored colour when the card's fill is
  // replaced by the system canvas. Use its ink, retaining distinct shapes.
  "@media (forced-colors: active)": { color: "CanvasText" },
} as const;

export const TOOL_PENDING_DOT_SX = (theme: Theme) => ({
  width: uiSize(6),
  height: uiSize(6),
  borderRadius: "50%",
  bgcolor: cssTint(tokenVar("text.secondary"), theme.palette.mode === "dark" ? 0.45 : 0.38),
});

export const TOOL_SPINNER_MOBILE_SX = {
  "& .MuiCircularProgress-svg": {
    animation: "none",
    transform: "none",
    animationPlayState: "inherit",
  },
  "& .MuiCircularProgress-circle": {
    animation: "matrix-loading-dash 600ms linear infinite",
    animationPlayState: "inherit",
  },
  "@media (prefers-reduced-motion: reduce)": {
    "& .MuiCircularProgress-circle": { animation: "none" },
  },
} as const;

/** Unified trailing status icon slot for collapsed tool cards.
 *  Keeps constant slot geometry across pending -> in_progress ->
 *  completed/failed/interrupted so text never shifts or reflows on change.
 *  Both `in_progress` and `pending` render the active loading ring because
 *  providers such as Claude Code execute tools directly from `pending` without
 *  emitting an intermediate `in_progress` update. */
export function ToolStatusSlot({
  status,
  desktop,
}: {
  status: string;
  desktop: boolean;
}): React.JSX.Element {
  const running = status === "in_progress" || status === "pending";
  const failed = status === "failed";
  const interrupted = status === "interrupted" || status === "cancelled";
  return (
    <Box component="span" data-tool-status-slot sx={TOOL_STATUS_SLOT_SX}>
      {running ? (
        <CircularProgress
          size="0.92em"
          color="primary"
          aria-hidden
          data-tool-status-glyph={status === "pending" ? "pending" : "in_progress"}
          sx={desktop ? undefined : TOOL_SPINNER_MOBILE_SX}
        />
      ) : failed ? (
        <ErrorRounded
          aria-hidden
          data-tool-status-glyph="failed"
          sx={{ ...TOOL_STATUS_ICON_SX, color: tokenVar("status.error.fg") }}
        />
      ) : interrupted ? (
        <WarningRounded
          aria-hidden
          data-tool-status-glyph="interrupted"
          sx={{ ...TOOL_STATUS_ICON_SX, color: tokenVar("status.warning.fg") }}
        />
      ) : status === "completed" ? (
        <CheckCircleOutline
          color="success"
          aria-hidden
          data-tool-status-glyph="completed"
          sx={TOOL_STATUS_ICON_SX}
        />
      ) : (
        <Box
          component="span"
          aria-hidden
          data-tool-status-glyph="unknown"
          sx={TOOL_PENDING_DOT_SX}
        />
      )}
    </Box>
  );
}
