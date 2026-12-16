import { useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Box } from "@mui/material";
import {
  UI_FONT_FAMILY,
  UI_MOTION,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../../ui/tokens/designTokens";
import { useUiTokens } from "../../ui/primitives/useUiTokens";
import { cssTint, shadeVar } from "../../ui/themes/variables";
import { useDesktopWorkspace } from "../DesktopWorkspaceController";
import { type DesktopCommand, useDesktopCommandActions } from "./DesktopCommandProvider";
import {
  mountSpatialHintHost,
  type SpatialHintReading,
  SPATIAL_BADGE_HEIGHT,
  SPATIAL_BADGE_MIN_WIDTH,
  SPATIAL_BADGE_PADDING,
} from "./spatialHintController";
import { type HintRect, matchingSpatialHints, spatialHintJumpCommand } from "./spatialHintJump";

function rectStyle(rect: HintRect) {
  return {
    left: rect.left,
    top: rect.top,
    width: rect.right - rect.left,
    height: rect.bottom - rect.top,
  };
}

/** Paint only: placement and keyboard admission share the controller's one
 * snapshot. Prefix changes neither measure the DOM nor move any badges. */
export function SpatialHintOverlayView({ reading }: { reading: SpatialHintReading }) {
  const tokens = useUiTokens();
  const matching = matchingSpatialHints(reading.hints, reading.prefix);
  const spotlight = reading.prefix.length > 0;
  const preview = spotlight && matching.length <= 8 ? matching : [];
  const accentCap = {
    bgcolor: tokens.accent.solid,
    color: tokens.accent.contrastText,
    borderColor: tokens.border.focus,
    boxShadow: `0 0 0 1px ${tokens.accent.focusHalo}, ${tokens.shadow.control}`,
  };
  return (
    <Box
      data-desktop-spatial-hint-overlay=""
      data-hint-prefix={reading.prefix}
      sx={{
        position: "fixed",
        inset: 0,
        pointerEvents: "none",
        zIndex: (theme) =>
          `calc(max(${theme.zIndex.tooltip}, var(--matrix-desktop-layer-top-z, 0)) + 20)`,
        "& [data-hint-veil]": {
          position: "absolute",
          inset: 0,
          bgcolor: cssTint(shadeVar(tokens.mode), tokens.mode === "dark" ? 0.14 : 0.05),
        },
        "& [data-hint-preview]": {
          position: "absolute",
          boxSizing: "border-box",
          border: `1px solid ${tokens.border.focus}`,
          borderRadius: `${UI_RADIUS.inset}px`,
          boxShadow: `0 0 0 2px ${tokens.accent.focusHalo}, 0 0 8px ${tokens.accent.focusHalo}`,
        },
        "& [data-desktop-spatial-hint]": {
          position: "absolute",
          display: "inline-flex",
          alignItems: "center",
          justifyContent: "center",
          boxSizing: "border-box",
          minWidth: uiSize(SPATIAL_BADGE_MIN_WIDTH),
          height: uiSize(SPATIAL_BADGE_HEIGHT),
          px: uiSize(SPATIAL_BADGE_PADDING),
          borderRadius: `${UI_RADIUS.inset}px`,
          border: `1px solid ${tokens.border.strong}`,
          boxShadow: tokens.shadow.control,
          bgcolor: tokens.text.primary,
          color: tokens.surface.canvas,
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: UI_TYPE.xs,
          fontWeight: UI_WEIGHT.strong,
          fontVariantNumeric: "tabular-nums",
          letterSpacing: "0.05em",
          textTransform: "uppercase",
          lineHeight: 1,
          whiteSpace: "nowrap",
          transition: `opacity ${UI_MOTION.instant}, transform ${UI_MOTION.instant}`,
        },
        "& [data-hint-tier='hot'], & [data-hint-spotlight='true']": accentCap,
        "& [data-hint-match='false']": {
          opacity: 0,
          transform: "scale(0.88)",
          pointerEvents: "none",
        },
        "& [data-hint-typed]": { opacity: 0.45 },
        "@media (prefers-reduced-motion: reduce)": {
          "& [data-desktop-spatial-hint]": { transition: "none" },
        },
      }}
    >
      <Box data-hint-veil="" aria-hidden />
      {preview.map((hint) => (
        <Box
          key={hint.label}
          data-hint-preview={hint.label}
          aria-hidden
          style={rectStyle(hint.rect)}
        />
      ))}
      {reading.hints.map((hint) => {
        const matches = hint.label.startsWith(reading.prefix);
        const typed = matches ? hint.label.slice(0, reading.prefix.length) : "";
        return (
          <Box
            key={hint.label}
            data-desktop-spatial-hint={hint.label}
            data-hint-tier={hint.label.length === 1 ? "hot" : "outer"}
            data-hint-match={String(matches)}
            data-hint-spotlight={String(spotlight && matches)}
            aria-hidden
            style={{
              left: hint.badge.left,
              top: hint.badge.top,
              width: hint.badge.right - hint.badge.left,
            }}
          >
            {typed && <span data-hint-typed="">{typed.toUpperCase()}</span>}
            {hint.label.slice(typed.length).toUpperCase()}
          </Box>
        );
      })}
      <Box
        data-hint-hud=""
        data-hint-match-count={matching.length}
        role="status"
        style={rectStyle(reading.hud)}
        sx={{
          position: "absolute",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          gap: uiSize(8),
          boxSizing: "border-box",
          border: `1px solid ${tokens.border.default}`,
          borderRadius: `${UI_RADIUS.control}px`,
          boxShadow: tokens.shadow.control,
          bgcolor: tokens.surface.elevated,
          color: tokens.text.secondary,
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: UI_TYPE.sm,
          fontVariantNumeric: "tabular-nums",
          whiteSpace: "nowrap",
          overflow: "hidden",
        }}
      >
        <Box component="span" sx={{ color: tokens.text.primary, fontWeight: UI_WEIGHT.strong }}>
          HINT
        </Box>
        <Box
          component="span"
          sx={{ minWidth: "2ch", color: tokens.accent.fg, fontWeight: UI_WEIGHT.strong }}
        >
          {reading.prefix.toUpperCase() || "—"}
        </Box>
        <span>
          {matching.length} {matching.length === 1 ? "match" : "matches"}
        </span>
      </Box>
    </Box>
  );
}

/** A paint-only portal. Keyboard and popup handoff live in the one guarded
 * controller, so a second host cannot mount another set of badges. */
export function DesktopSpatialHintOverlay({
  command = spatialHintJumpCommand,
}: {
  command?: DesktopCommand;
}): React.JSX.Element | null {
  const workspace = useDesktopWorkspace();
  const { execute, register } = useDesktopCommandActions();
  const [reading, setReading] = useState<SpatialHintReading | null>(null);
  const live = useRef({ workspace, execute, register, command });
  live.current = { workspace, execute, register, command };
  useLayoutEffect(
    () =>
      mountSpatialHintHost({
        register: () => live.current.register(live.current.command),
        workspace: () => live.current.workspace,
        execute: () => live.current.execute(live.current.command.id, { anyScope: true }),
        publish: setReading,
      }),
    [],
  );
  return reading ? createPortal(<SpatialHintOverlayView reading={reading} />, document.body) : null;
}
